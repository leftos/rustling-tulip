//! Writes a PNG of the native client's real window showing one view, filled
//! with fixed fake content by a scripted fake daemon. No daemon starts, and
//! the user's config dir and live sessions are never read or written. The
//! window opens cloaked and is never activated, so it never shows on screen
//! or takes focus; its pixels are read with `PrintWindow`.
//!
//! `cargo run -p rustling-tulip-native --example shot -- [<view>] [<out.png>]`
//!
//! Views: `main` (the default: the sidebar and a split tab), `main-compact`
//! (the same window with the sidebar's leaves one line each), `main-tabs`
//! (the same window with the sidebar grouped by tab, `s-petal` running the
//! `subagents` shot's subagents), `main-narrow`
//! (the tulip tab split three ways, its narrow headers' buttons in their ⋯
//! menus), `source-control`, `diff`, `settings`, `spawn` (the spawn dialog with its
//! Target dropdown open), `viewer` (a viewer tab
//! over a small Rust file, scrolled to a line) and `viewer-md` (a viewer tab
//! over a Markdown file, rendered), `dashboard`, `dashboard-repo` (the
//! Dashboard's By repo lanes over the same sessions, a dispatch run's bar in
//! its chart, and the plan strips of a repo with five To do issues and of one
//! with none), `dashboard-repo-narrow` (the same lanes in the `main` view's
//! window), `connections` (the host
//! picker with a saved tailnet host and a saved SSH host),
//! `connections-ssh` (its add form switched to SSH, filled in, after a
//! passing Test connection) and `connections-scan-error` (the host picker
//! over a tailnet scan that failed with a long error), `multi-host` (the
//! main window with the tailnet host "box" online, one of its sessions in a
//! pane of the first tab, and the tailnet host "lab" offline), `spawn-hosts`
//! (the spawn
//! dialog over those hosts, its Target dropdown closed), `settings-hosts`
//! (Settings on the Claude page over those hosts, the host selector showing
//! This PC), `settings-dashboard` (Settings on the Dashboard tab with a keyed
//! provider chosen, its key stored, some spend and a Test result), `settings-linear`
//! (Settings on the Linear tab: on, a saved key, the workspace and its teams
//! and a passing Test), `menu`
//! (the sessions panel's ⋯
//! menu open over the repo rows, with a toast over the panes), `chat` (the
//! Petal pane switched to its chat, a row of each kind, an answer with one
//! stretch open and two closed, and a live answer) and `summary` (the Petal
//! pane switched to its summary: three lines, the second one open, under a
//! pinned Permission card), `themes-edit` (the theme editor on a duplicate of
//! Nord with its Ground edited) and `themes` (the Themes modal over Settings,
//! over a user theme, a broken file and a file named after a built-in).
//! `settings-sounds` shows Settings on the Notifications tab with the Needs
//! you sound dropdown open, `settings-toast-position` the same tab scrolled
//! to the Toast position picker by a search for it, and `toast` a Needs you card on a permission,
//! with Allow and Deny, and a Finished card, as
//! the app's own toasts draw them. `open-shell` shows the Open a shell
//! dialog with a folder path longer than its field, the caret at its end.
//! `safe-start` shows the prompt a start after a crashed one raises, asking
//! whether to open the two tabs it holds or start without them.
//! `exited` shows the card a stopped session's pane draws over its
//! terminal, "Session exited (code 3)" with Restart, New session… and Remove
//! pane, and `abandoned` the card over a session a daemon restart left
//! behind, "Session abandoned during daemon restart." with a last prompt,
//! Resume and Dismiss, each in the bottom pane of the main view's tab.
//! `empty-main` shows the main area with no tab open, offering Spawn a
//! session and Open shell over the sidebar, and `first-connect` the layout
//! chooser a first connect over active sessions raises, drawn over the bare
//! "No tab open" area a client with no tab list yet shows.
//! `panes-accent` shows a 2x2 grid of four panes with the Theme pane
//! focused, and `panes-accent-chosen` the same grid with the Periwinkle
//! pane focused.
//! `update` shows Settings scrolled to its
//! update rows with a ready update in the footer, and `update-notes` the
//! What's new window the footer's button opens over that ready update.
//! `phone-home` shows the phone app's Home in a 390x844 window inside a
//! phone's 62 pt top and 34 pt bottom insets, over one saved host listing
//! two repos: one with a session waiting on a three-option question, which
//! the Needs you tray above the list shows as its one card, the other with
//! a working session and an idle one.
//! `phone-home-sorted` shows the same Home in the Desktop tabs order, "box"
//! listing `host_layouts`: its own layout's tabs, `Relay` (the waiting relay
//! session, then the working one), a tab nobody named (the idle scrollback
//! session, headed by its repo) and `Release` (the other waiting session),
//! as groups, each row naming its repo.
//! `phone-home-hosts` shows the same Home with a second saved host, "lab",
//! listing one repo of fourteen sessions under it, scrolled to its end:
//! "lab"'s header pinned over the list's top, and each row's host chip;
//! both hosts run a release older than the feed's newest, so each header
//! carries its Behind badge.
//! `phone-update-host` shows the phone's Update host page over Settings'
//! Hosts page for "box", a host behind the feed's newest that can update on
//! request: the question, its sessions and Update and Cancel; and
//! `phone-update-host-breaks` the same page whose release check finds a
//! release that ends sessions and breaks the protocol, with both warnings.
//! `phone-home-linear` shows the same Home with its working session titled
//! [`PHONE_TITLE_LINE`]: the row's title leading with the `RT-12` chip
//! behind a dot, the rest of the title after it, and no card raised.
//! `phone-sheet` shows the same Home with the working session's long-press
//! sheet open over a scrim: its label, Stop and Cancel.
//! `phone-session` shows the same Home's working session opened: its
//! page's header with Back, the label, `Working` and the Terminal toggle
//! over its loaded chat: a message, three read calls drawn one per row, an
//! answer with a little Markdown and a Bash call, the composer under them
//! with `Message` in its field and its Keys tray open.
//! `phone-session-sheet` shows that page, no dock open, with the `chat`
//! view's question pending: its prompt sheet raised over a scrim, the
//! desktop's question card in it over the Esc, up and down keys.
//! `phone-composer-edit` shows that page, no dock open, with
//! [`COMPOSER_EDIT_TEXT`] typed into the composer and its first word held
//! down: the word selected between its two handles and the edit bar (Cut,
//! Copy, Paste, Select All) open above it.
//! `phone-terminal` shows the same Home's idle session as a shell with no
//! agent, opened on its Terminal page: the shell's screen in the live
//! terminal at the phone's width, the key bar under it. The width the
//! terminal sizes its PTY to is logged.
//! `phone-linear` shows that Terminal page with [`PHONE_LINEAR_LINE`]
//! under the shell's screen and its issue identifier tapped: the issue's
//! Linear card raised as a bottom sheet over a scrim, filled with its
//! state, priority, title, project, release, assignee and updated time,
//! over Open in Linear.
//! `plan` shows the Plan tab over a fresh board of three repos, with every
//! kind of card; `plan-empty` that tab on a host with no Linear key, and
//! `plan-error` the board kept after a failed read. `plan-backlog` is the
//! `plan` board with the Backlog column open over a fresh team and a stale
//! one, and a fourth repo with no team. `plan-detail` is the `plan` board
//! with blocked RT-135's detail docked on the right, every section filled and
//! a live session on it; `plan-detail-narrow` the same in a 900 px window,
//! where the detail takes the whole tab.
//! `phone-linear-title` shows the `phone-session` page with its working
//! session titled [`PHONE_TITLE_LINE`]: the header's title leading with
//! the `RT-12` chip behind a dot, the rest of the title after it,
//! and no card raised.
//! `phone-settings` shows the same Home's Settings button tapped: Settings'
//! header with Back and its title over the category list.
//! `phone-settings-appearance` shows Settings' Appearance page: its header
//! with Back and the title `Appearance`, the theme list with the one in use
//! marked, and the text-size row under them.
//! `phone-settings-keys` shows Settings' Keys page: the key bar's preview,
//! the hint, a row per key, then Add key and Restore defaults.
//! `phone-settings-key-edit` shows that page with the Ctrl+C key's editor
//! open: the header's title `Key` over the key's preview as the bar draws
//! it, the label field, the `Presses` label and the key's one press on two
//! lines (key `c` with its drag handle, then Ctrl lit, Alt, Shift and
//! Remove), Add press and Save, and Remove key.
//! `phone-settings-replies` shows Settings' Quick replies page: each set's
//! name over a row per group, its title over its reply count and a chevron.
//! `phone-settings-reply-group` shows the agent set's `common` group open:
//! the header's title `Group` over its Title row and its five replies.
//! `phone-spawn` shows Home's New tapped over the `phone-home` fixture: the
//! New session page's header with Back over the form on "box"'s relay repo:
//! the Target row, the Runtime chips, the agent's Main fields, the worktree
//! rows with the suggested branch, Advanced closed and Spawn.
//! `phone-spawn-target` shows that page's Target picker over the
//! `phone-home-hosts` fixture's two hosts: the search field over a group
//! per host, "box"'s repos then "lab"'s.
//! `phone-spawn-advanced` shows the form with Advanced open, scrolled to its
//! end: Extra arguments' help over two env rows, the second named as a
//! secret is, so its value is masked, then Add and Spawn.
//! `phone-viewer` shows the `phone-home` fixture's viewer page over a saved
//! Rust file: the header with `Back`, the file's name, its host and its path
//! on that host, over the file's highlighted lines.
//! `phone-viewer-md` shows that page over a saved Markdown file: the header
//! over the file's rendered Markdown.
//! `phone-browser` shows the `phone-home` fixture's host browser over Home on
//! "box"'s checkout: the header with `Back`, the host, the folder's path and
//! `Show hidden`, over the parent row, the folders and then the files of the
//! host's two pages, a hidden folder and file left out.
//! `phone-ipad` shows the `phone-home` fixture in two panes in an iPad's
//! 1180x820 landscape window with no insets: Home's list, its tray and its
//! Settings button in the 320 pt list pane, the working session's row
//! marked, and beside it that session's page (header with no Back, label,
//! `Working`, the Terminal toggle) over its loaded chat and composer.
//! `phone-ipad-portrait` shows the same in an iPad's 820x1180 portrait
//! window inside its 24 pt top and 20 pt bottom insets.
//! `phone-ipad-collapsed` shows `phone-ipad` with Home's list collapsed:
//! the session's page across the whole window, its header leading with
//! `Show list`.
//! `phone-landscape-home` shows the same in an iPhone's 874x402 window on
//! its side, inside its 21 pt bottom inset and 62 pt side insets.
//! `phone-landscape-terminal` shows that session's Terminal page there after
//! its Terminal toggle: the terminal filling the screen with no header, the
//! key bar carrying Back and `Working`.
//! The PNG goes to
//! `.tmp/shots/<view>.png` under the repo root unless `<out.png>` is given;
//! the window's layout file is kept beside it in `.ui/` and cleared on every
//! run.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use daemon_client::device_tokens::{DeviceTokenStore as _, MemoryTokens};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::channel::oneshot;
use futures::future::BoxFuture;
use futures::{FutureExt as _, StreamExt as _};
use gpui::{
    App, AppContext as _, AsyncApp, Bounds, Context, Edges, Entity, IntoElement, Keystroke, Render,
    Window, WindowBounds, WindowHandle, WindowInsets, WindowOptions, div, prelude::*, px, size,
};
use protocol::{
    AgentCommandEntry, ChatEntry, ChatOption, ChatPrompt, ChatPromptKind, ChatQuestionTab,
    ChatScreen, ClientMessage, ComposerState, DaemonMessage, DirEntry, GridNode, PaneFollow,
    PathKind, ScriptFacts, SessionSnapshot, SplitDirection, StretchLine, SummarySource, ToolKind,
    ToolOutcome, WorkShell, WorkSubagent,
};
use rustling_tulip_native::TranscriptView;
use rustling_tulip_native::builtin_themes::DRACULA;
use rustling_tulip_native::chat::{ChatMode, PaneView, RowShape};
use rustling_tulip_native::connection_picker::{PeerSource, SshTestCancel, SshTester};
use rustling_tulip_native::fonts;
use rustling_tulip_native::offscreen::show_cloaked;
use rustling_tulip_native::perf_pills::PillLevel;
use rustling_tulip_native::phone::push::UnsupportedPlatform;
use rustling_tulip_native::phone::quick_replies::ReplySet;
use rustling_tulip_native::phone::{PhoneLayout, PhoneRoot};
use rustling_tulip_native::target::{HostKey, SshHost, Target};
use rustling_tulip_native::theme_store::{THEMES_DIR, ThemeStore};
use rustling_tulip_native::ui_theme::theme;
use rustling_tulip_native::update::{Breaks, BreaksOffer, LastResult, Ready, Updater};
use rustling_tulip_native::{
    Activity, AppToast, AppToastKind, AskBlock, AskBox, AskChoice, Assets, CardText, Clock,
    Connection, FOOTER_HEIGHT, FileFilter, FilePicker, FolderPicker, HandshakeInfo,
    NATIVE_PROTOCOL_VERSIONS, NetCommand, NetEvent, Notifier, NotifyKind, NotifyState, OpenFailure,
    Opener, PhoneFetched, RAIL_ITEM_HEIGHT, RAIL_WIDTH, RootDeps, RootView, SavePicker,
    SystemToastPlacer, TOAST_CARD_WIDTH, TextInput, ToastKind, ToastPresses, ToastSpec, Transport,
    TypedRow, ViewerLoad, bind_keys, card_height, key_of, remote_access::Autostart, toast_card,
};
use serde_json::{Value, json};
use tailnet::{PeerStatus, Status, TailnetError};

/// The window's size in logical pixels, the client's own.
const WINDOW_SIZE: (u16, u16) = (1000, 640);
/// The `dashboard` shot's window: wide enough for every column of the By
/// status view.
const DASHBOARD_WINDOW_SIZE: (u16, u16) = (2000, 900);

/// The window `toast` draws its three cards in.
const TOAST_WINDOW_SIZE: (u16, u16) = (420, 760);
/// The `dashboard-compact` shot's window: the 1080p the view must fit.
const DASHBOARD_COMPACT_WINDOW_SIZE: (u16, u16) = (1920, 1080);
/// The `dashboard-repo-narrow` shot's window: the `main` view's width, tall
/// enough that the lane rows show below the Need you column.
const DASHBOARD_REPO_NARROW_WINDOW_SIZE: (u16, u16) = (1000, 1120);
/// The `costs` shot's window: tall enough for every block of the Costs tab.
const COSTS_WINDOW_SIZE: (u16, u16) = (1400, 1320);
/// The `costs` shot's Costs tab.
const COSTS_TAB: &str = "tab-costs";
/// The Plan shots' window.
const PLAN_WINDOW_SIZE: (u16, u16) = (1600, 900);
/// The Plan detail shots' windows: tall enough for every section.
const PLAN_DETAIL_WINDOW_SIZE: (u16, u16) = (1600, 1300);
const PLAN_NARROW_WINDOW_SIZE: (u16, u16) = (900, 1300);
/// The issue the Plan detail shots open.
const PLAN_DETAIL_ISSUE: &str = "RT-135";
/// The Plan shots' Plan tab.
const PLAN_TAB: &str = "tab-plan";
/// The `summary` shot's window: tall enough for the split's top pane to
/// hold the pinned card, all three lines with one open, the strip and the
/// composer.
const SUMMARY_WINDOW_SIZE: (u16, u16) = (1000, 1000);
/// The `chat` shot's window: tall enough for the split's top pane to hold
/// the finished answer with its stretches above the newest rows.
const CHAT_WINDOW_SIZE: (u16, u16) = (1000, 1100);
/// The `spawn-hosts` shot's window: tall enough for the dialog to show its
/// grouped picker above the branch field the keyboard opens on.
const SPAWN_HOSTS_WINDOW_SIZE: (u16, u16) = (1000, 1300);
/// The `phone-home` shot's window: a phone held upright, in points.
const PHONE_WINDOW_SIZE: (u16, u16) = (390, 844);
/// The safe area the `phone-home` shot draws inside: the top and bottom
/// insets the iPhone simulator reported in the gpui iOS spike.
const PHONE_INSET_TOP: f32 = 62.0;
const PHONE_INSET_BOTTOM: f32 = 34.0;
/// The `phone-ipad` shot's window: an iPad in landscape, in points, with no
/// insets.
const IPAD_WINDOW_SIZE: (u16, u16) = (1180, 820);
/// The `phone-ipad-portrait` shot's window: an iPad held upright.
const IPAD_PORTRAIT_WINDOW_SIZE: (u16, u16) = (820, 1180);
/// The safe area the `phone-ipad-portrait` shot draws inside.
const IPAD_INSET_TOP: f32 = 24.0;
const IPAD_INSET_BOTTOM: f32 = 20.0;
/// The `phone-landscape-home` shot's window: an iPhone on its side.
const PHONE_LANDSCAPE_WINDOW_SIZE: (u16, u16) = (874, 402);
/// The safe area the `phone-landscape-home` shot draws inside: the home
/// indicator's band at the bottom and the camera's on each side.
const PHONE_LANDSCAPE_INSET_BOTTOM: f32 = 21.0;
const PHONE_LANDSCAPE_INSET_SIDE: f32 = 62.0;
/// The folder under the shot's temp dir the phone shots' fetched copies
/// sit in.
const SHOT_PHONE_COPIES: &str = "copies";
/// The Rust file the `phone-viewer` shot fetches, as its name and its path
/// on the host.
const SHOT_PHONE_RS_NAME: &str = "server.rs";
const SHOT_PHONE_RS_PATH: &str = "/Users/builder/source/rustling-tulip/crates/daemon/src/server.rs";
/// The Rust file the `phone-viewer` shot shows.
const SHOT_PHONE_RS: &str = r"//! Where a session's terminal is drawn.
//!
//! The pane follows the grid the daemon streams.

use std::sync::Arc;

/// How many rows a pane keeps before it trims.
const KEEP_ROWS: usize = 10_000;

/// A session's terminal as the client draws it.
pub struct Terminal {
    /// The rows the daemon sent, oldest first.
    rows: Vec<Arc<str>>,
}

impl Terminal {
    /// Appends `row`, trimming the oldest once the cap is reached.
    pub fn push(&mut self, row: Arc<str>) {
        if self.rows.len() == KEEP_ROWS {
            self.rows.remove(0);
        }
        self.rows.push(row);
    }
}
";
/// The Markdown file the `phone-viewer-md` shot fetches, as its name and
/// its path on the host.
const SHOT_PHONE_MD_NAME: &str = "README.md";
const SHOT_PHONE_MD_PATH: &str = "/Users/builder/source/rustling-tulip/README.md";
/// The Markdown file the `phone-viewer-md` shot shows.
const SHOT_PHONE_MD: &str = "# Rustling Tulip\n\nA native client for many parallel agent sessions.\n\n## What it does\n\n- Runs each session in its own terminal on the host that owns it.\n- Keeps the sidebar, tabs and panes in step across hosts.\n\n```sh\ncargo run --release\n```\n";
/// How many session rows the `phone-home` shot's Home lists.
const PHONE_HOME_ROWS: usize = 4;
/// The working session whose sheet the `phone-sheet` shot opens, and
/// whose page the `phone-session` shot shows.
const PHONE_SHEET_SESSION: &str = "b-pwa";
/// How many rows the `phone-session` shot's chat draws: each of its seven
/// top-level entries, its three reads being too few to fold, and its script
/// one row (the calls it ran are not rows).
const PHONE_SESSION_ROWS: usize = 7;
/// The prompt the `phone-session-sheet` shot's sheet raises: the `chat`
/// view's question.
const PHONE_SHEET_PROMPT: &str = "ask-1";
/// The session the `phone-terminal` shot opens on its Terminal page: Home's
/// idle session, listed as a shell with no agent in that view.
const PHONE_TERMINAL_SESSION: &str = "b-trim";
/// How long the window gets to draw the fixture before the view is driven.
const LOAD_WAIT: Duration = Duration::from_millis(1500);
/// How long the view gets to answer the input that reaches it.
const DRIVE_WAIT: Duration = Duration::from_millis(1000);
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
/// The port and pid the fake handshake reports.
const FAKE_PORT: u16 = 4242;
const FAKE_PID: u32 = 1;

/// The Source control item's place on the rail, after Sessions and Needs You.
/// The rail's buttons stack from its top with no gap, each
/// [`RAIL_ITEM_HEIGHT`] tall.
const SOURCE_CONTROL_ITEM: f32 = 2.0;
/// The Dashboard button's place on the rail, after the three panel items.
const DASHBOARD_ITEM: f32 = 3.0;
/// The Dashboard tab the `dashboard` shot's open makes.
const DASHBOARD_TAB: &str = "t-dashboard";

const TULIP: &str = "rustling-tulip";
const YAAT: &str = "yaat";
const WORKSPACE: &str = "flight-deck";
const TULIP_PATH: &str = r"D:\src\rustling-tulip";
/// The dispatch run the `dispatch` shot shows, and the pane following it.
const SHOT_RUN: &str = "r-shot";
const SHOT_RUN_PANE: &str = "p-run";
/// The subagent the `subagents` shot follows, and the pane following it.
const SHOT_SUBAGENT: &str = "a1c0ffee";
const SHOT_SUBAGENT_PANE: &str = "p-sub";
const YAAT_PATH: &str = r"D:\src\yaat";
const DECK_SERVER: &str = "deck-server";
const DECK_CLIENT: &str = "deck-client";
const DECK_SERVER_PATH: &str = r"D:\src\flight-deck\deck-server";
const DECK_CLIENT_PATH: &str = r"D:\src\flight-deck\deck-client";
const PETAL_TREE: &str = r"D:\worktrees\wt.feat-petal-footer\rustling-tulip";
const RECOVER_TREE: &str = r"D:\worktrees\wt.feat-recover-keys\rustling-tulip";
const PETAL_BRANCH: &str = "feat/petal-footer";
const DIFF_TAB: &str = "t-diff";
const DIFF_PATH: &str = "apps/native/src/footer.rs";
const VIEWER_TAB: &str = "t-viewer";
/// The file the `viewer` shot views, and the line its open asks for.
const VIEWER_FILE: &str = "footer.rs";
const VIEWER_LINE: u32 = 30;
/// The file the `viewer-md` shot views.
const VIEWER_MD_FILE: &str = "README.md";
/// The `summary` shot's line drawn open: the second of its three.
const SUMMARY_OPEN_LINE: &str = "t1";
/// The stretch the `chat` shot's finished answer draws open, with a closed
/// stretch nested in it and another closed beside it.
const CHAT_OPEN_STRETCH: &str = "pills";
/// The prompt id the `chat-model-picker` shot's card answers.
const MODEL_PICKER_PROMPT: &str = "model-1";
/// The prompt id the `chat-btw` shot's card closes.
const BTW_PROMPT: &str = "btw-1";
/// The `chat` shot's running Bash call, drawn open one statement per line.
const FOOTER_SPECS: &str = "cargo build -p rustling-tulip-native 2>&1 | tail -n 3; \
     cargo nextest run -p rustling-tulip-native -E 'test(/footer/)' > .tmp/footer.log 2>&1 && \
     echo specs passed || tail -n 20 .tmp/footer.log; git status --short apps/native/src/footer.rs";
/// The log that call writes, which the `chat` shot tails under its card.
const FOOTER_LOG: &str = "C:/dev/petal/.tmp/footer.log";
/// What the fake daemon's follow of [`FOOTER_LOG`] sends: nextest's
/// coloured lines, the colours stripped in the box.
const FOOTER_LOG_TEXT: &str = "\x1b[32;1m    Starting\x1b[0m 4 tests across 1 binary\n\
     \x1b[32;1m        PASS\x1b[0m [   0.412s] ui ui_footer::the_pills_keep_their_gap\n\
     \x1b[32;1m        PASS\x1b[0m [   0.388s] ui ui_footer::the_status_chip_reads_calm\n\
     \x1b[32;1m        PASS\x1b[0m [   0.405s] ui ui_footer::the_branch_chip_truncates\r\n";

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::WARN)
        .init();
    let shot = Shot::from_args(std::env::args().skip(1))?;
    shot.prepare()?;
    let outcome: Rc<RefCell<Option<Result<()>>>> = Rc::new(RefCell::new(None));
    let slot = Rc::clone(&outcome);
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            if let Err(err) = start(shot, Rc::clone(&slot), cx) {
                *slot.borrow_mut() = Some(Err(err));
                cx.quit();
            }
        });
    outcome
        .take()
        .unwrap_or_else(|| Err(anyhow!("the app quit before the shot was taken")))
}

/// One of the windows the shot can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Main,
    MainCompact,
    MainTabs,
    MainNarrow,
    SourceControl,
    Diff,
    Settings,
    SettingsClaude,
    Spawn,
    Jump,
    Viewer,
    ViewerMd,
    Dashboard,
    DashboardCompact,
    DashboardRepo,
    DashboardRepoNarrow,
    Connections,
    ConnectionsSsh,
    ConnectionsScanError,
    Menu,
    Update,
    UpdateNotes,
    UpdateCountdown,
    Chat,
    ChatCompact,
    ChatModelPicker,
    ChatBtw,
    ChatDraftClear,
    Summary,
    Themes,
    ThemesEdit,
    MultiHost,
    SpawnHosts,
    SettingsHosts,
    SettingsDashboard,
    SettingsLinear,
    SettingsAccounts,
    SettingsAccountsRows,
    Toast,
    SettingsSounds,
    SettingsToastPosition,
    Accounts,
    Gates,
    Costs,
    Plan,
    PlanEmpty,
    PlanError,
    PlanBacklog,
    PlanDetail,
    PlanDetailNarrow,
    OpenShell,
    SafeStart,
    PanesAccent,
    PanesAccentChosen,
    UpdateHost,
    UpdateHostBreaks,
    Dispatch,
    DispatchLog,
    Subagents,
    HostRebind,
    Perf,
    Exited,
    Abandoned,
    EmptyMain,
    FirstConnect,
    PhoneHome,
    PhoneHomeSorted,
    PhoneHomeHosts,
    PhoneUpdateHost,
    PhoneUpdateHostBreaks,
    PhoneHomeLinear,
    PhoneSheet,
    PhoneSession,
    PhoneSessionSheet,
    PhoneComposerEdit,
    PhoneTerminal,
    PhoneLinear,
    PhoneLinearTitle,
    PhoneSettings,
    PhoneSettingsAppearance,
    PhoneSettingsKeys,
    PhoneSettingsKeyEdit,
    PhoneSettingsReplies,
    PhoneSettingsReplyGroup,
    PhoneSpawn,
    PhoneSpawnTarget,
    PhoneSpawnAdvanced,
    PhoneViewer,
    PhoneViewerMd,
    PhoneBrowser,
    PhoneIpad,
    PhoneIpadPortrait,
    PhoneIpadCollapsed,
    PhoneLandscapeHome,
    PhoneLandscapeTerminal,
    PhonePairing,
}

impl View {
    const ALL: [Self; 96] = [
        Self::Main,
        Self::MainCompact,
        Self::MainTabs,
        Self::MainNarrow,
        Self::SourceControl,
        Self::Diff,
        Self::Settings,
        Self::SettingsClaude,
        Self::Spawn,
        Self::Jump,
        Self::Viewer,
        Self::ViewerMd,
        Self::Dashboard,
        Self::DashboardCompact,
        Self::DashboardRepo,
        Self::DashboardRepoNarrow,
        Self::Connections,
        Self::ConnectionsSsh,
        Self::ConnectionsScanError,
        Self::Menu,
        Self::Update,
        Self::UpdateNotes,
        Self::UpdateCountdown,
        Self::Chat,
        Self::ChatCompact,
        Self::ChatModelPicker,
        Self::ChatBtw,
        Self::ChatDraftClear,
        Self::Summary,
        Self::Themes,
        Self::ThemesEdit,
        Self::MultiHost,
        Self::SpawnHosts,
        Self::SettingsHosts,
        Self::SettingsDashboard,
        Self::SettingsLinear,
        Self::SettingsAccounts,
        Self::SettingsAccountsRows,
        Self::SettingsSounds,
        Self::SettingsToastPosition,
        Self::Accounts,
        Self::Gates,
        Self::Costs,
        Self::Plan,
        Self::PlanEmpty,
        Self::PlanError,
        Self::PlanBacklog,
        Self::PlanDetail,
        Self::PlanDetailNarrow,
        Self::Toast,
        Self::OpenShell,
        Self::SafeStart,
        Self::PanesAccent,
        Self::PanesAccentChosen,
        Self::UpdateHost,
        Self::UpdateHostBreaks,
        Self::Dispatch,
        Self::DispatchLog,
        Self::Subagents,
        Self::HostRebind,
        Self::Perf,
        Self::Exited,
        Self::Abandoned,
        Self::EmptyMain,
        Self::FirstConnect,
        Self::PhoneHome,
        Self::PhoneHomeSorted,
        Self::PhoneHomeHosts,
        Self::PhoneUpdateHost,
        Self::PhoneUpdateHostBreaks,
        Self::PhoneHomeLinear,
        Self::PhoneSheet,
        Self::PhoneSession,
        Self::PhoneSessionSheet,
        Self::PhoneComposerEdit,
        Self::PhoneTerminal,
        Self::PhoneLinear,
        Self::PhoneLinearTitle,
        Self::PhoneSettings,
        Self::PhoneSettingsAppearance,
        Self::PhoneSettingsKeys,
        Self::PhoneSettingsKeyEdit,
        Self::PhoneSettingsReplies,
        Self::PhoneSettingsReplyGroup,
        Self::PhoneSpawn,
        Self::PhoneSpawnTarget,
        Self::PhoneSpawnAdvanced,
        Self::PhoneViewer,
        Self::PhoneViewerMd,
        Self::PhoneBrowser,
        Self::PhoneIpad,
        Self::PhoneIpadPortrait,
        Self::PhoneIpadCollapsed,
        Self::PhoneLandscapeHome,
        Self::PhoneLandscapeTerminal,
        Self::PhonePairing,
    ];

    /// Whether the view draws the Plan tab.
    fn shows_plan(self) -> bool {
        matches!(
            self,
            Self::Plan | Self::PlanEmpty | Self::PlanError | Self::PlanBacklog
        ) || self.shows_plan_detail()
    }

    /// Whether the view draws an issue's detail on the Plan tab.
    fn shows_plan_detail(self) -> bool {
        matches!(self, Self::PlanDetail | Self::PlanDetailNarrow)
    }

    /// Whether the view is the phone app's, drawn over `PhoneRoot`.
    fn is_phone(self) -> bool {
        matches!(
            self,
            Self::PhoneHome
                | Self::PhoneHomeSorted
                | Self::PhoneHomeHosts
                | Self::PhoneUpdateHost
                | Self::PhoneUpdateHostBreaks
                | Self::PhoneHomeLinear
                | Self::PhoneSheet
                | Self::PhoneSession
                | Self::PhoneSessionSheet
                | Self::PhoneComposerEdit
                | Self::PhoneTerminal
                | Self::PhoneLinear
                | Self::PhoneLinearTitle
                | Self::PhoneSettings
                | Self::PhoneSettingsAppearance
                | Self::PhoneSettingsKeys
                | Self::PhoneSettingsKeyEdit
                | Self::PhoneSettingsReplies
                | Self::PhoneSettingsReplyGroup
                | Self::PhoneSpawn
                | Self::PhoneSpawnTarget
                | Self::PhoneSpawnAdvanced
                | Self::PhoneViewer
                | Self::PhoneViewerMd
                | Self::PhoneBrowser
                | Self::PhoneIpad
                | Self::PhoneIpadPortrait
                | Self::PhoneIpadCollapsed
                | Self::PhoneLandscapeHome
                | Self::PhoneLandscapeTerminal
                | Self::PhonePairing
        )
    }

    /// Whether the view draws the phone in two panes: Home's list beside a
    /// selected session.
    fn is_two_pane(self) -> bool {
        matches!(
            self,
            Self::PhoneIpad
                | Self::PhoneIpadPortrait
                | Self::PhoneIpadCollapsed
                | Self::PhoneLandscapeHome
        )
    }

    /// Whether the view opens the fixture's working session over its chat.
    fn opens_session(self) -> bool {
        matches!(
            self,
            Self::PhoneSession
                | Self::PhoneSessionSheet
                | Self::PhoneComposerEdit
                | Self::PhoneLinearTitle
                | Self::PhoneLandscapeTerminal
        ) || self.is_two_pane()
    }

    /// Whether the view draws an iPhone on its side, whose layout is
    /// [`PhoneLayout::TerminalFull`].
    fn is_landscape(self) -> bool {
        matches!(
            self,
            Self::PhoneLandscapeHome | Self::PhoneLandscapeTerminal
        )
    }

    /// The insets the phone's root draws inside, as the device reports them.
    fn phone_insets(self) -> WindowInsets {
        let (top, right, bottom, left) = match self {
            Self::PhoneIpad | Self::PhoneIpadCollapsed => (0.0, 0.0, 0.0, 0.0),
            Self::PhoneIpadPortrait => (IPAD_INSET_TOP, 0.0, IPAD_INSET_BOTTOM, 0.0),
            Self::PhoneLandscapeHome | Self::PhoneLandscapeTerminal => (
                0.0,
                PHONE_LANDSCAPE_INSET_SIDE,
                PHONE_LANDSCAPE_INSET_BOTTOM,
                PHONE_LANDSCAPE_INSET_SIDE,
            ),
            _ => (PHONE_INSET_TOP, 0.0, PHONE_INSET_BOTTOM, 0.0),
        };
        WindowInsets {
            safe_area: Edges {
                top: px(top),
                right: px(right),
                bottom: px(bottom),
                left: px(left),
            },
            ..WindowInsets::default()
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::MainCompact => "main-compact",
            Self::MainTabs => "main-tabs",
            Self::MainNarrow => "main-narrow",
            Self::SourceControl => "source-control",
            Self::Diff => "diff",
            Self::Settings => "settings",
            Self::SettingsClaude => "settings-claude",
            Self::Spawn => "spawn",
            Self::Jump => "jump",
            Self::Viewer => "viewer",
            Self::ViewerMd => "viewer-md",
            Self::Dashboard => "dashboard",
            Self::DashboardCompact => "dashboard-compact",
            Self::DashboardRepo => "dashboard-repo",
            Self::DashboardRepoNarrow => "dashboard-repo-narrow",
            Self::Connections => "connections",
            Self::ConnectionsSsh => "connections-ssh",
            Self::ConnectionsScanError => "connections-scan-error",
            Self::Menu => "menu",
            Self::Update => "update",
            Self::UpdateNotes => "update-notes",
            Self::UpdateCountdown => "update-countdown",
            Self::Chat => "chat",
            Self::ChatCompact => "chat-compact",
            Self::ChatModelPicker => "chat-model-picker",
            Self::ChatBtw => "chat-btw",
            Self::ChatDraftClear => "chat-draft-clear",
            Self::Summary => "summary",
            Self::Themes => "themes",
            Self::ThemesEdit => "themes-edit",
            Self::MultiHost => "multi-host",
            Self::SpawnHosts => "spawn-hosts",
            Self::SettingsHosts => "settings-hosts",
            Self::SettingsDashboard => "settings-dashboard",
            Self::SettingsLinear => "settings-linear",
            Self::SettingsAccounts => "settings-accounts",
            Self::SettingsAccountsRows => "settings-accounts-rows",
            Self::SettingsSounds => "settings-sounds",
            Self::SettingsToastPosition => "settings-toast-position",
            Self::Accounts => "accounts",
            Self::Gates => "gates",
            Self::Costs => "costs",
            Self::Plan => "plan",
            Self::PlanEmpty => "plan-empty",
            Self::PlanError => "plan-error",
            Self::PlanBacklog => "plan-backlog",
            Self::PlanDetail => "plan-detail",
            Self::PlanDetailNarrow => "plan-detail-narrow",
            Self::OpenShell => "open-shell",
            Self::SafeStart => "safe-start",
            Self::PanesAccent => "panes-accent",
            Self::PanesAccentChosen => "panes-accent-chosen",
            Self::UpdateHost => "update-host",
            Self::UpdateHostBreaks => "update-host-breaks",
            Self::Toast => "toast",
            Self::Dispatch => "dispatch",
            Self::DispatchLog => "dispatch-log",
            Self::Subagents => "subagents",
            Self::HostRebind => "host-rebind",
            Self::Perf => "perf",
            Self::Exited => "exited",
            Self::Abandoned => "abandoned",
            Self::EmptyMain => "empty-main",
            Self::FirstConnect => "first-connect",
            Self::PhoneHome => "phone-home",
            Self::PhoneHomeSorted => "phone-home-sorted",
            Self::PhoneHomeHosts => "phone-home-hosts",
            Self::PhoneUpdateHost => "phone-update-host",
            Self::PhoneUpdateHostBreaks => "phone-update-host-breaks",
            Self::PhoneHomeLinear => "phone-home-linear",
            Self::PhoneSheet => "phone-sheet",
            Self::PhoneSession => "phone-session",
            Self::PhoneSessionSheet => "phone-session-sheet",
            Self::PhoneComposerEdit => "phone-composer-edit",
            Self::PhoneTerminal => "phone-terminal",
            Self::PhoneLinear => "phone-linear",
            Self::PhoneLinearTitle => "phone-linear-title",
            Self::PhoneSettings => "phone-settings",
            Self::PhoneSettingsAppearance => "phone-settings-appearance",
            Self::PhoneSettingsKeys => "phone-settings-keys",
            Self::PhoneSettingsKeyEdit => "phone-settings-key-edit",
            Self::PhoneSettingsReplies => "phone-settings-replies",
            Self::PhoneSettingsReplyGroup => "phone-settings-reply-group",
            Self::PhoneSpawn => "phone-spawn",
            Self::PhoneSpawnTarget => "phone-spawn-target",
            Self::PhoneSpawnAdvanced => "phone-spawn-advanced",
            Self::PhoneViewer => "phone-viewer",
            Self::PhoneViewerMd => "phone-viewer-md",
            Self::PhoneBrowser => "phone-browser",
            Self::PhoneIpad => "phone-ipad",
            Self::PhoneIpadPortrait => "phone-ipad-portrait",
            Self::PhoneIpadCollapsed => "phone-ipad-collapsed",
            Self::PhoneLandscapeHome => "phone-landscape-home",
            Self::PhoneLandscapeTerminal => "phone-landscape-terminal",
            Self::PhonePairing => "phone-pairing",
        }
    }

    /// How many rounds of input reach the view, each given [`DRIVE_WAIT`]
    /// to draw before the next: the add form opens from the picker, its SSH
    /// segment is pressed once drawn, and its Host field takes typing only
    /// once drawn; the update shot checks and opens Settings, then moves the
    /// keyboard to Check now, which scrolls the update rows into view; the
    /// update-notes shot checks, then opens the What's new window over the
    /// update it found; a
    /// summary line opens only once the lines have arrived; the Themes
    /// modal opens over Settings once drawn, and takes its Down once drawn;
    /// the editor opens on the modal once drawn, its input takes the keyboard
    /// once drawn and takes its typing once focused; the chat opens, then its
    /// stretch, Bash card and Tail box, then scrolls up to the box once drawn;
    /// Claude's page opens, then the wheel takes it down to its Hooks
    /// section; the accounts page opens at its top, then wheels down to the
    /// auto-switch block that ends it; the host-rebind shot opens the jump
    /// palette, then runs its `Rebind box's sessions…` row.
    fn steps(self) -> usize {
        match self {
            Self::ConnectionsSsh => 4,
            Self::Themes | Self::Chat | Self::SettingsDashboard => 3,
            Self::ThemesEdit => 5,
            // The jump palette opens, then takes its query and Enter.
            Self::HostRebind
            | Self::PanesAccentChosen
            | Self::Update
            | Self::UpdateNotes
            | Self::Summary
            | Self::SettingsClaude
            | Self::SettingsLinear
            | Self::SettingsAccounts
            // The Dashboard opens, then the asking row's drawer.
            | Self::Dashboard
            // The chat opens over the terminal's draft, then its Clear arms.
            | Self::ChatDraftClear => 2,
            _ => 1,
        }
    }

    /// The window's size for this view.
    fn window_size(self) -> (u16, u16) {
        match self {
            Self::Dashboard => DASHBOARD_WINDOW_SIZE,
            Self::Costs => COSTS_WINDOW_SIZE,
            Self::Plan | Self::PlanEmpty | Self::PlanError | Self::PlanBacklog => PLAN_WINDOW_SIZE,
            Self::PlanDetail => PLAN_DETAIL_WINDOW_SIZE,
            Self::PlanDetailNarrow => PLAN_NARROW_WINDOW_SIZE,
            Self::Toast => TOAST_WINDOW_SIZE,
            Self::DashboardCompact | Self::DashboardRepo => DASHBOARD_COMPACT_WINDOW_SIZE,
            Self::DashboardRepoNarrow => DASHBOARD_REPO_NARROW_WINDOW_SIZE,
            Self::Summary => SUMMARY_WINDOW_SIZE,
            Self::Chat
            | Self::ChatCompact
            | Self::ChatModelPicker
            | Self::ChatBtw
            | Self::ChatDraftClear => CHAT_WINDOW_SIZE,
            Self::SpawnHosts => SPAWN_HOSTS_WINDOW_SIZE,
            Self::PhoneHome
            | Self::PhoneHomeSorted
            | Self::PhoneHomeHosts
            | Self::PhoneUpdateHost
            | Self::PhoneUpdateHostBreaks
            | Self::PhoneHomeLinear
            | Self::PhoneSheet
            | Self::PhoneSession
            | Self::PhoneSessionSheet
            | Self::PhoneComposerEdit
            | Self::PhoneTerminal
            | Self::PhoneLinear
            | Self::PhoneLinearTitle
            | Self::PhoneSettings
            | Self::PhoneSettingsAppearance
            | Self::PhoneSettingsKeys
            | Self::PhoneSettingsKeyEdit
            | Self::PhoneSettingsReplies
            | Self::PhoneSettingsReplyGroup
            | Self::PhoneSpawn
            | Self::PhoneSpawnTarget
            | Self::PhoneSpawnAdvanced
            | Self::PhoneViewer
            | Self::PhoneViewerMd
            | Self::PhoneBrowser
            | Self::PhonePairing => PHONE_WINDOW_SIZE,
            Self::PhoneIpad | Self::PhoneIpadCollapsed => IPAD_WINDOW_SIZE,
            Self::PhoneIpadPortrait => IPAD_PORTRAIT_WINDOW_SIZE,
            Self::PhoneLandscapeHome | Self::PhoneLandscapeTerminal => PHONE_LANDSCAPE_WINDOW_SIZE,
            _ => WINDOW_SIZE,
        }
    }

    fn parse(name: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|view| view.name() == name)
            .ok_or_else(|| {
                let names: Vec<&str> = Self::ALL.iter().map(|view| view.name()).collect();
                anyhow!("unknown view {name:?}; the views are {}", names.join(", "))
            })
    }

    /// Whether the phone view opens over the `phone-home-hosts` shot's
    /// hosts: "box", then "lab", both online.
    fn pages_hosts(self) -> bool {
        matches!(self, Self::PhoneHomeHosts | Self::PhoneSpawnTarget)
    }

    /// Whether the view opens over the `multi-host` shot's hosts: "box"
    /// online, "lab" offline.
    fn on_hosts(self) -> bool {
        matches!(
            self,
            Self::MultiHost
                | Self::HostRebind
                | Self::SpawnHosts
                | Self::SettingsHosts
                | Self::UpdateHost
                | Self::UpdateHostBreaks
                | Self::Perf
        )
    }

    /// Whether `root` shows this view.
    #[expect(
        clippy::too_many_lines,
        reason = "a flat exhaustive match over the views"
    )]
    fn reached(self, root: &RootView) -> bool {
        match self {
            // Drawn by `start_toast_shot`, in a window with no root view,
            // and by `start_phone_home_shot`, which checks its own rows.
            Self::Toast
            | Self::PhoneHome
            | Self::PhoneHomeSorted
            | Self::PhoneHomeHosts
            | Self::PhoneUpdateHost
            | Self::PhoneUpdateHostBreaks
            | Self::PhoneHomeLinear
            | Self::PhoneSheet
            | Self::PhoneSession
            | Self::PhoneSessionSheet
            | Self::PhoneComposerEdit
            | Self::PhoneTerminal
            | Self::PhoneLinear
            | Self::PhoneLinearTitle
            | Self::PhoneSettings
            | Self::PhoneSettingsAppearance
            | Self::PhoneSettingsKeys
            | Self::PhoneSettingsKeyEdit
            | Self::PhoneSettingsReplies
            | Self::PhoneSettingsReplyGroup
            | Self::PhoneSpawn
            | Self::PhoneSpawnTarget
            | Self::PhoneSpawnAdvanced
            | Self::PhoneViewer
            | Self::PhoneViewerMd
            | Self::PhoneBrowser
            | Self::PhoneIpad
            | Self::PhoneIpadPortrait
            | Self::PhoneIpadCollapsed
            | Self::PhoneLandscapeHome
            | Self::PhoneLandscapeTerminal
            | Self::PhonePairing => true,
            // The popover open over the fake daemon's accounts.
            Self::Accounts => root.accounts_open() && root.accounts_chip_text().is_some(),
            // The Gates panel over the fake daemon's gate state.
            Self::Gates => root.shown_activity() == Activity::Gates,
            // The Costs tab over the fake daemon's report.
            Self::Costs => root.costs_active() && root.costs_report_known(),
            // The Plan tab over the fake daemon's board.
            Self::Plan | Self::PlanEmpty | Self::PlanError => {
                root.plan_active() && root.plan_board_known()
            }
            Self::PlanBacklog => root.plan_active() && root.plan_backlog_known(),
            Self::PlanDetail | Self::PlanDetailNarrow => {
                root.plan_active() && root.plan_detail_known()
            }
            Self::OpenShell => root.shell_dialog_open(),
            Self::SafeStart => root.start_prompt_open(),
            // The tulip tab's session pane beside the pane following a
            // working dispatch run and drawing its transcript as chat rows,
            // or as a log, the run listed under its repo.
            Self::Dispatch => dispatch_reached(root, TranscriptView::Chat),
            Self::DispatchLog => dispatch_reached(root, TranscriptView::Log),
            Self::Subagents => subagents_reached(root),
            // The rebind dialog over "box", its own layout and the laptop's
            // to follow.
            Self::HostRebind => {
                root.host_rebind_open()
                    && root
                        .host_rebind_controls()
                        .iter()
                        .any(|(selector, _)| selector == "host-rebind-follow-client-box")
            }
            // This PC's and box's pills, each with its sample, under the open menu.
            Self::Perf => {
                let pills = root.perf_pills();
                root.perf_menu_open()
                    && pills.len() == 2
                    && pills.iter().all(|(_, pill)| pill.level != PillLevel::Muted)
            }
            // The Update host confirm over "box", listing its two sessions.
            Self::UpdateHost => root
                .host_update_dialog()
                .is_some_and(|dialog| dialog.sessions.len() == 2),
            // The same dialog once its release check found both breaks.
            Self::UpdateHostBreaks => root
                .host_update_dialog()
                .is_some_and(|dialog| dialog.sessions.len() == 2 && dialog.warnings.len() == 2),
            Self::Main | Self::MainCompact | Self::MainTabs | Self::MainNarrow => {
                !root.sidebar_containers().is_empty() && !root.tab_ids().is_empty()
            }
            // The four-pane grid with its Theme pane focused.
            Self::PanesAccent => root.focused_pane().as_deref() == Some("p1"),
            // The same grid with the Periwinkle pane focused from the jump
            // palette.
            Self::PanesAccentChosen => root.focused_pane().as_deref() == Some("p3"),
            Self::SourceControl => root.activity() == Activity::SourceControl,
            Self::Diff => root.active_tab_id() == Some(DIFF_TAB),
            Self::Settings => root.settings_open(),
            Self::SettingsClaude => root.settings_open() && root.settings_tab() == "Claude",
            Self::SettingsAccounts => root.settings_open() && root.settings_tab() == "Accounts",
            Self::SettingsAccountsRows => {
                root.settings_open() && root.settings_tab() == "Accounts"
            }
            Self::SettingsSounds => {
                root.settings_open() && root.open_sound_list() == Some(NotifyKind::NeedsYou)
            }
            Self::SettingsToastPosition => {
                root.settings_open() && root.settings_tab() == "Notifications"
            }
            Self::Spawn => root.spawn_dialog_open(),
            Self::Jump => root.quick_jump_open(),
            Self::Viewer | Self::ViewerMd => {
                root.active_tab_id() == Some(VIEWER_TAB)
                    && root
                        .viewer_tab(VIEWER_TAB)
                        .is_some_and(|tab| tab.load() == ViewerLoad::Loaded)
            }
            Self::Dashboard
            | Self::DashboardCompact
            | Self::DashboardRepo
            | Self::DashboardRepoNarrow => {
                let lanes = matches!(self, Self::DashboardRepo | Self::DashboardRepoNarrow);
                root.active_tab_id() == Some(DASHBOARD_TAB)
                    && (!lanes || root.plan_board_known())
                    && root
                        .dashboard_view_rows()
                        .iter()
                        .flat_map(|(_, rows)| rows)
                        .any(|row| row.context != "—")
            }
            Self::Chat => {
                root.pane_shows_chat("p1")
                    && root
                        .chat_answer_stretchtext("s-petal", "a1")
                        .iter()
                        .any(|(_, key)| key == CHAT_OPEN_STRETCH)
                    && root
                        .chat_answer_text("s-petal", "a1")
                        .is_some_and(|text| text.contains("bottom edge"))
                    && root.chat_tool_lines("s-petal", "t3").len() > 1
                    && root
                        .chat_tail_lines("s-petal", FOOTER_LOG)
                        .is_some_and(|lines| lines.len() > 1)
            }
            // The run of two scripts and then read, search and run calls
            // near the chat's end, drawn as one Compact line at its bottom
            // with the scripts' lines under it.
            Self::ChatCompact => {
                root.pane_shows_chat("p1")
                    && root.chat_mode() == ChatMode::Compact
                    && root.chat_display_rows("s-petal").iter().any(
                        |row| matches!(row, RowShape::Run { ids, .. } if ids.first().is_some_and(|id| id == "x1")),
                    )
            }
            // The chat with the `/model` picker's card up, its current
            // model row ticked.
            Self::ChatModelPicker => {
                root.pane_shows_chat("p1")
                    && root
                        .chat_card("s-petal")
                        .is_some_and(|(prompt, _)| prompt == MODEL_PICKER_PROMPT)
            }
            // The chat with an answered `/btw` side question's card up.
            Self::ChatBtw => {
                root.pane_shows_chat("p1")
                    && root
                        .chat_card("s-petal")
                        .is_some_and(|(prompt, _)| prompt == BTW_PROMPT)
            }
            // The chat over a terminal draft, its Clear armed: the note
            // beside Pull, Send, Confirm clear and Cancel.
            Self::ChatDraftClear => {
                root.pane_shows_chat("p1") && root.draft_clear_armed("s-petal")
            }
            Self::Summary => {
                root.pane_view("p1") == PaneView::Summary
                    && root.summary_line_open("s-petal", SUMMARY_OPEN_LINE)
                    && !root.chat_rows("s-petal").is_empty()
            }
            Self::Connections => {
                root.connection_picker_open() && root.connection_picker_scan_text().is_none()
            }
            Self::ConnectionsSsh => {
                root.connection_picker_ssh_result().as_deref()
                    == Some(&*format!("Connected: {SHOT_SSH_SHORT}"))
            }
            Self::ConnectionsScanError => {
                root.connection_picker_scan_text() == Some(shot_scan_error_text())
            }
            Self::Menu => root.sidebar_more_open() && !root.toasts().is_empty(),
            Self::Update => root.settings_open() && root.update_footer_text().is_some(),
            Self::UpdateNotes => {
                root.whats_new_open() && root.whats_new_text().as_deref() == Some(SHOT_NOTES)
            }
            // The countdown toast This PC's daemon raised.
            Self::UpdateCountdown => root
                .toasts()
                .iter()
                .any(|toast| toast.title.starts_with("Updating in")),
            Self::SettingsDashboard => {
                root.settings_open()
                    && root.settings_tab() == "Dashboard"
                    && root
                        .dashboard_test_result()
                        .is_some_and(|result| result.contains(" ms "))
            }
            Self::SettingsLinear => {
                root.settings_open()
                    && root.settings_tab() == "Linear"
                    && root
                        .linear_test_result()
                        .is_some_and(|result| result.starts_with("Reached"))
            }
            Self::Themes => root.themes_modal_open(),
            Self::ThemesEdit => root
                .themes_editor()
                .is_some_and(rustling_tulip_native::themes::ThemeEditor::is_dirty),
            Self::SpawnHosts => root.spawn_dialog_open() && Self::MultiHost.reached(root),
            // This PC and box choosable, lab listed offline.
            Self::SettingsHosts => {
                let choices = root.settings_host_choices();
                Self::SettingsClaude.reached(root)
                    && choices.len() == 3
                    && choices.iter().filter(|(_, open)| *open).count() == 2
            }
            Self::MultiHost => {
                !root.tab_ids().is_empty()
                    && root
                        .sidebar_containers()
                        .iter()
                        .flat_map(|container| &container.leaves)
                        .any(|leaf| leaf.id == BOX_SESSION)
            }
            // The exited card over the tulip tab's bottom pane.
            Self::Exited => !root.exited_overlay_selectors().is_empty(),
            // The abandoned card over that pane, its session counted once.
            Self::Abandoned => {
                root.sidebar_abandoned_count() == 1
                    && root
                        .pane_notice_selectors()
                        .contains(&format!("abandoned-card-{SHOT_STOPPED_PANE}"))
            }
            // No tab open, the chooser's choices drawn over it.
            Self::EmptyMain => root.no_tab_choices_shown(),
            // The first-connect chooser over that empty main area.
            Self::FirstConnect => root.layout_chooser_open(),
        }
    }
}

/// The folder the `open-shell` shot puts in the Open a shell dialog: longer
/// than its field.
const SHOT_SHELL_FOLDER: &str = r"C:\Users\someone\source\repos\a-very-long-folder-name\with\several\levels\of\nesting\to-overflow-the-field";

/// The Ground the `themes-edit` shot types.
const SHOT_EDITED_GROUND: &str = "#5a6478";

/// What to show and where to write it.
struct Shot {
    view: View,
    out: PathBuf,
    ui_dir: PathBuf,
}

impl Shot {
    fn from_args(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let view = View::parse(args.next().as_deref().unwrap_or("main"))?;
        let out = match args.next() {
            Some(out) => PathBuf::from(out),
            None => default_dir()?.join(format!("{}.png", view.name())),
        };
        if let Some(extra) = args.next() {
            bail!("unexpected argument {extra:?}; usage: shot [<view>] [<out.png>]");
        }
        let out = std::path::absolute(&out)
            .with_context(|| format!("resolving the output path {}", out.display()))?;
        let dir = out
            .parent()
            .with_context(|| format!("the output path {} has no folder", out.display()))?;
        let ui_dir = dir.join(".ui");
        Ok(Self { view, out, ui_dir })
    }

    /// The sample file the view needs in place before it draws, if any.
    fn sample_text(&self) -> Option<&'static str> {
        match self.view {
            View::Viewer => Some(FOOTER_OLD),
            View::ViewerMd => Some(README_MD),
            View::Main
            | View::MainCompact
            | View::MainTabs
            | View::MainNarrow
            | View::SourceControl
            | View::Diff
            | View::Settings
            | View::SettingsClaude
            | View::Spawn
            | View::Jump
            | View::Dashboard
            | View::DashboardCompact
            | View::DashboardRepo
            | View::DashboardRepoNarrow
            | View::Connections
            | View::ConnectionsSsh
            | View::ConnectionsScanError
            | View::Menu
            | View::Update
            | View::UpdateNotes
            | View::UpdateCountdown
            | View::Chat
            | View::ChatCompact
            | View::ChatModelPicker
            | View::ChatBtw
            | View::ChatDraftClear
            | View::Summary
            | View::Themes
            | View::ThemesEdit
            | View::MultiHost
            | View::SpawnHosts
            | View::SettingsHosts
            | View::SettingsDashboard
            | View::SettingsLinear
            | View::SettingsAccounts
            | View::SettingsAccountsRows
            | View::SettingsSounds
            | View::SettingsToastPosition
            | View::Accounts
            | View::Gates
            | View::Costs
            | View::Plan
            | View::PlanEmpty
            | View::PlanError
            | View::PlanBacklog
            | View::PlanDetail
            | View::PlanDetailNarrow
            | View::OpenShell
            | View::SafeStart
            | View::PanesAccent
            | View::PanesAccentChosen
            | View::UpdateHost
            | View::UpdateHostBreaks
            | View::Dispatch
            | View::DispatchLog
            | View::Subagents
            | View::HostRebind
            | View::Perf
            | View::Exited
            | View::Abandoned
            | View::EmptyMain
            | View::FirstConnect
            | View::PhoneHome
            | View::PhoneHomeSorted
            | View::PhoneHomeHosts
            | View::PhoneUpdateHost
            | View::PhoneUpdateHostBreaks
            | View::PhoneHomeLinear
            | View::PhoneSheet
            | View::PhoneSession
            | View::PhoneSessionSheet
            | View::PhoneComposerEdit
            | View::PhoneTerminal
            | View::PhoneLinear
            | View::PhoneLinearTitle
            | View::PhoneSettings
            | View::PhoneSettingsAppearance
            | View::PhoneSettingsKeys
            | View::PhoneSettingsKeyEdit
            | View::PhoneSettingsReplies
            | View::PhoneSettingsReplyGroup
            | View::PhoneSpawn
            | View::PhoneSpawnTarget
            | View::PhoneSpawnAdvanced
            | View::PhoneViewer
            | View::PhoneViewerMd
            | View::PhoneBrowser
            | View::PhoneIpad
            | View::PhoneIpadPortrait
            | View::PhoneIpadCollapsed
            | View::PhoneLandscapeHome
            | View::PhoneLandscapeTerminal
            | View::PhonePairing
            | View::Toast => None,
        }
    }

    /// Creates the output folders and clears the layout an earlier run saved,
    /// so every run starts from the same state; a `main-compact` shot then
    /// seeds the sidebar's compact leaf density, which no keystroke in a
    /// cloaked window can reach.
    fn prepare(&self) -> Result<()> {
        std::fs::create_dir_all(&self.ui_dir)
            .with_context(|| format!("creating {}", self.ui_dir.display()))?;
        let saved = self.ui_dir.join("native-ui.json");
        if let Err(err) = std::fs::remove_file(&saved)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(err).with_context(|| format!("clearing {}", saved.display()));
        }
        let sample_text = self.sample_text();
        if let Some(text) = sample_text {
            let sample = self.viewer_sample();
            return std::fs::write(&sample, text)
                .with_context(|| format!("writing {}", sample.display()));
        }
        if matches!(self.view, View::Update | View::UpdateNotes) {
            let installer = self.ui_dir.join(SHOT_INSTALLER);
            return std::fs::write(&installer, b"stand-in installer")
                .with_context(|| format!("writing {}", installer.display()));
        }
        if self.view == View::Themes {
            return self.seed_themes();
        }
        let state = match self.view {
            View::MainCompact => compact_ui_state(),
            View::MainTabs => json!({ "sidebar_view": "tabs" }),
            View::Dashboard => json!({ "dashboard": { "view": "by_status" } }),
            View::DashboardCompact => json!({ "dashboard": { "view": "compact" } }),
            View::DashboardRepo | View::DashboardRepoNarrow => {
                json!({ "dashboard": { "view": "repo" } })
            }
            View::Connections | View::ConnectionsSsh | View::ConnectionsScanError => {
                connections_ui_state()
            }
            View::MultiHost
            | View::HostRebind
            | View::SpawnHosts
            | View::SettingsHosts
            | View::UpdateHost
            | View::UpdateHostBreaks => multi_host_ui_state(),
            View::Perf => perf_ui_state(),
            View::PhoneHomeSorted => phone_home_sorted_ui_state(),
            View::PhoneHomeHosts | View::PhoneSpawnTarget => phone_home_hosts_ui_state(),
            View::PhoneIpadCollapsed => phone_ipad_collapsed_ui_state(),
            view if view.is_phone() => phone_home_ui_state(),
            _ => return Ok(()),
        };
        let layout = serde_json::to_vec_pretty(&state)
            .with_context(|| format!("serializing the layout for {}", saved.display()))?;
        std::fs::write(&saved, layout).with_context(|| format!("writing {}", saved.display()))?;
        if matches!(self.view, View::PhoneViewer | View::PhoneViewerMd) {
            return self.seed_phone_viewer();
        }
        Ok(())
    }

    /// Writes the `themes` shot's user themes: one good, one that does not
    /// parse, and one named after a built-in. A run starts from none.
    fn seed_themes(&self) -> Result<()> {
        let dir = self.ui_dir.join(THEMES_DIR);
        if let Err(err) = std::fs::remove_dir_all(&dir)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(err).with_context(|| format!("clearing {}", dir.display()));
        }
        let id = ThemeStore::new(dir.clone())
            .save("Harbour", &DRACULA, Some("dracula"), Some("dracula"))
            .map_err(|err| anyhow!("saving the shot's theme: {err}"))?;
        std::fs::copy(dir.join(format!("{id}.json")), dir.join("nord.json"))
            .with_context(|| format!("writing the shadow file in {}", dir.display()))?;
        std::fs::write(dir.join("broken.json"), "{")
            .with_context(|| format!("writing the broken file in {}", dir.display()))
    }

    /// The file the `viewer` or `viewer-md` shot's tab views, beside the
    /// layout file.
    fn viewer_sample(&self) -> PathBuf {
        let file = if self.view == View::ViewerMd {
            VIEWER_MD_FILE
        } else {
            VIEWER_FILE
        };
        self.ui_dir.join(file)
    }

    /// The fetched copy the `phone-viewer` or `phone-viewer-md` shot's page
    /// shows, under the shot's copies folder.
    fn seed_phone_viewer(&self) -> Result<()> {
        let (host_path, text) = if self.view == View::PhoneViewerMd {
            (SHOT_PHONE_MD_PATH, SHOT_PHONE_MD)
        } else {
            (SHOT_PHONE_RS_PATH, SHOT_PHONE_RS)
        };
        let path = self
            .ui_dir
            .join(SHOT_PHONE_COPIES)
            .join(shot_phone_local_path(host_path));
        let dir = path
            .parent()
            .with_context(|| format!("the copy {} has no folder", path.display()))?;
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
    }
}

/// The layout a `main-compact` shot starts from: the sidebar's leaves one
/// line each. A file holding the general section alone loads as the layout
/// defaults everywhere else, which is what a missing file loads as.
fn compact_ui_state() -> Value {
    json!({ "general": { "leaf_density": "compact" } })
}

/// The tailnet host the `connections` shots have saved, not yet paired.
const SHOT_TAILNET_HOST: &str = "box.tail1234.ts.net";
/// The SSH host the `connections` shots have saved.
const SHOT_SSH_SAVED: &str = "me@buildbox";
/// The SSH host the `connections-ssh` shot types, and its short name.
const SHOT_SSH_TYPED: &str = "me@devbox";
const SHOT_SSH_SHORT: &str = "devbox";

/// The layout the `connections` shots start from: a saved tailnet host,
/// which had 4 sessions last time, and a saved SSH host switched off.
fn connections_ui_state() -> Value {
    json!({
        "saved_hosts": [
            { "name": SHOT_TAILNET_HOST, "port": 8787 },
            { "kind": "ssh", "name": SHOT_SSH_SAVED, "enabled": false },
        ],
        "host_session_counts": { SHOT_TAILNET_HOST: 4 },
    })
}

/// The tailnet host the `multi-host` shot has saved and cannot reach.
const SHOT_LAB_HOST: &str = "lab.tail1234.ts.net";
/// The repo the `multi-host` shot's "box" lists, and its one session.
const BOX_REPO: &str = "relay";
const BOX_REPO_PATH: &str = r"D:\src\relay";
const BOX_SESSION: &str = "b-relay";
/// The jump palette query the `host-rebind` shot runs: its row for "box".
const SHOT_REBIND_QUERY: &str = "rebind box";

/// The layout the `multi-host` shot starts from: "box" and "lab" saved and
/// switched on, so launch connects both.
fn multi_host_ui_state() -> Value {
    json!({
        "saved_hosts": [
            { "name": SHOT_TAILNET_HOST, "port": 8787 },
            { "name": SHOT_LAB_HOST, "port": 8787 },
        ],
    })
}

/// The layout the `perf` shot starts from: the `multi-host` shot's, with
/// This PC and "box" tracked.
fn perf_ui_state() -> Value {
    let mut state = multi_host_ui_state();
    state["perf_tracked"] = json!(["local", SHOT_TAILNET_HOST]);
    state
}

/// The layout the `phone-home` shot starts from: "box" alone saved.
fn phone_home_ui_state() -> Value {
    json!({ "saved_hosts": [{ "name": SHOT_TAILNET_HOST, "port": 8787 }] })
}

/// The layout the `phone-home-sorted` shot starts from: the `phone-home`
/// one, Home in the Desktop tabs order.
fn phone_home_sorted_ui_state() -> Value {
    let mut state = phone_home_ui_state();
    state["phone_order"] = json!("desktop_tabs");
    state
}

/// The layout the `phone-ipad-collapsed` shot starts from: the
/// `phone-home` fixture's, its list collapsed.
fn phone_ipad_collapsed_ui_state() -> Value {
    let mut state = phone_home_ui_state();
    state["phone_list_collapsed"] = json!(true);
    state
}

/// The layout the `phone-home-hosts` shot starts from: "box", then "lab",
/// saved.
fn phone_home_hosts_ui_state() -> Value {
    json!({
        "saved_hosts": [
            { "name": SHOT_TAILNET_HOST, "port": 8787 },
            { "name": SHOT_LAB_HOST, "port": 8787 },
        ],
    })
}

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

/// Bytes in the GiB the `perf` shot's samples count in.
const SHOT_GIB: u64 = 1_073_741_824;

/// A `Perf` push of a machine at `cpu` percent with `used` of `total` bytes
/// of memory in use.
fn shot_perf(now: DateTime<Utc>, cpu: f32, used: u64, total: u64) -> DaemonMessage {
    DaemonMessage::Perf {
        sample: protocol::PerfSample {
            at: now,
            interval_ms: 2000,
            machine: protocol::MachineSample {
                cpu_percent: Some(cpu),
                mem_used_bytes: used,
                mem_total_bytes: total,
            },
        },
    }
}

/// The owner's tailnet as the `connections` shots see it: this PC and one
/// online laptop.
struct ShotPeers;

impl PeerSource for ShotPeers {
    fn status(&self) -> Result<Status, TailnetError> {
        let node = |name: &str| PeerStatus {
            dns_name: format!("{name}."),
            user_id: 1,
            online: true,
            ..PeerStatus::default()
        };
        Ok(Status {
            self_node: Some(node("this-pc.tail1234.ts.net")),
            peer: [("nodekey:0".to_owned(), node("laptop.tail1234.ts.net"))]
                .into_iter()
                .collect(),
        })
    }
}

/// The error the `connections-scan-error` shot's Tailscale fails with.
const SHOT_SCAN_ERROR: &str = "Tailscale could not report this PC's tailnet: the local \
                               tailscaled service did not answer. Start Tailscale and sign \
                               in, then open Connections again.";

/// The text the picker shows for [`SHOT_SCAN_ERROR`]: the error's `Display`.
fn shot_scan_error_text() -> String {
    TailnetError::Failed(SHOT_SCAN_ERROR.to_owned()).to_string()
}

/// A Tailscale whose every scan fails with [`SHOT_SCAN_ERROR`].
struct ShotPeersFailed;

impl PeerSource for ShotPeersFailed {
    fn status(&self) -> Result<Status, TailnetError> {
        Err(TailnetError::Failed(SHOT_SCAN_ERROR.to_owned()))
    }
}

/// A Test connection that every host passes, so the shot runs no `ssh`.
struct ShotSsh;

impl SshTester for ShotSsh {
    fn test(
        &self,
        _host: SshHost,
        _cancel: SshTestCancel,
    ) -> BoxFuture<'static, Result<(), String>> {
        futures::future::ready(Ok(())).boxed()
    }
}

/// Step `step` of the `themes` shot: Settings, then the modal over it, then
/// Down, so the preview shows the theme after the one in use.
fn drive_themes(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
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
fn drive_themes_edit(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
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
fn open_picker(window: &mut Window, cx: &mut App) -> Result<()> {
    open_picker_over(Arc::new(ShotPeers), window, cx)
}

/// Opens the Update host confirm over "box", as its Connections row's
/// Update host does.
fn open_update_host(window: &mut Window, cx: &mut App) -> Result<()> {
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
fn open_picker_over(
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
fn drive_connections_ssh(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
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

/// `.tmp/shots` under the repo root.
fn default_dir() -> Result<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .context("the native client's folder has no repo root two levels up")?;
    Ok(root.join(".tmp").join("shots"))
}

/// Opens the window on the fake daemon, then drives it to the view and
/// captures it; `slot` receives the outcome and the app quits.
fn start(shot: Shot, slot: Rc<RefCell<Option<Result<()>>>>, cx: &mut App) -> Result<()> {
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
type HostPair = (UnboundedSender<NetCommand>, UnboundedReceiver<NetEvent>);

/// Starts the fake daemon the `multi-host` shot's "box" answers with in
/// `view`, on a thread of its own, and returns the channels the window's
/// connection to "box" uses.
fn start_box_daemon(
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
fn start_remote_daemon(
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
fn deps(view: View, local: HostPair, remote: Option<HostPair>, ui_dir: &Path) -> RootDeps {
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

/// The ask block of a permission, with Allow and Deny.
fn permission_ask() -> AskBlock {
    let choice = |label: &str, choice| AskChoice {
        label: label.to_owned(),
        hint: None,
        choice,
        description: None,
    };
    AskBlock {
        session_id: "s1".to_owned(),
        label: "Permission ·".to_owned(),
        text: "Bash".to_owned(),
        command: Some("gh pr merge 118 --squash".to_owned()),
        since: Some(Utc::now()),
        choices: vec![
            choice("Allow", protocol::PromptChoice::Allow),
            choice("Deny", protocol::PromptChoice::Deny),
        ],
        questions: Vec::new(),
        typed: None,
    }
}

/// The ask block of a single-choice question whose three answers are long
/// sentences, each with a description.
fn question_ask() -> AskBlock {
    let choice = |index: u16, label: &str, description: &str| AskChoice {
        label: label.to_owned(),
        hint: Some((index + 1).to_string()),
        choice: protocol::PromptChoice::Option { index },
        description: Some(description.to_owned()),
    };
    AskBlock {
        session_id: "s3".to_owned(),
        label: "Question ·".to_owned(),
        text: "Which way should the release go out?".to_owned(),
        command: None,
        since: Some(Utc::now()),
        choices: vec![
            choice(
                0,
                "Tag it now and publish the installer once the signing step has passed",
                "The release goes out today, signed, with the notes as they stand.",
            ),
            choice(
                1,
                "Hold it until the phone app's terminal fixes land, then tag both together",
                "One release carries both changes; the notes cover the phone app too.",
            ),
            choice(
                2,
                "Publish a preview build only, for the people who asked to try it first",
                "Nothing is tagged; the preview channel gets the build.",
            ),
        ],
        questions: Vec::new(),
        typed: Some(AskBox::type_something()),
    }
}

/// A card's controls, doing nothing: nothing presses them in a shot. With
/// `typed`, the card draws its text box with that input.
fn idle_presses(typed: Option<Entity<TextInput>>) -> ToastPresses {
    ToastPresses {
        answer: Rc::new(|_, _, _| {}),
        go: Rc::new(|_, _, _| {}),
        dismiss: Rc::new(|_, _, _| {}),
        typed: typed.map(|input| TypedRow {
            input,
            send: Rc::new(|_, _, _| {}),
            take_keys: Rc::new(|_, _, _| {}),
        }),
    }
}

/// A Needs you card, a Finished card and a Needs you card asking a question
/// with long answers and its text box, as the app's own toasts draw them.
struct ToastShot {
    needs_you: AppToast,
    finished: AppToast,
    question: AppToast,
    /// The question card's text box input, empty, showing its placeholder.
    typed: Entity<TextInput>,
}

impl ToastShot {
    fn new(cx: &mut Context<Self>) -> Self {
        let typed = cx.new(|cx| TextInput::new("", AskBox::type_something().placeholder, cx));
        let toast = |id: &str, kind, title: &str, body: &str| {
            AppToast::new(
                key_of(&HostKey::Local, id),
                kind,
                title.to_owned(),
                body.to_owned(),
                Instant::now(),
            )
        };
        Self {
            needs_you: toast(
                "s1",
                AppToastKind::NeedsYou { has_answers: false },
                "Needs you · box",
                "Petal: Waiting for your permission to merge the pull request that \
                 moves the sessions table",
            )
            .waiting_on(Some(permission_ask()), None),
            finished: toast("s2", AppToastKind::Finished, "Finished", "Bramble"),
            question: toast(
                "s3",
                AppToastKind::NeedsYou { has_answers: false },
                "Needs you · web",
                "Thistle: Which way should the release go out?",
            )
            .waiting_on(Some(question_ask()), None),
            typed,
        }
    }
}

impl Render for ToastShot {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = |toast: &AppToast, typed: Option<Entity<TextInput>>, cx: &App| {
            div()
                .w(px(TOAST_CARD_WIDTH))
                .h(px(card_height(toast, false, &CardText::new(cx), f32::MAX)))
                .child(toast_card(toast, false, None, idle_presses(typed), cx))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(16.0))
            .bg(gpui::rgb(theme(cx).surface))
            .child(card(&self.needs_you, None, cx))
            .child(card(&self.finished, None, cx))
            .child(card(&self.question, Some(self.typed.clone()), cx))
    }
}

/// Opens [`ToastShot`] in a cloaked window, captures it, and quits; `slot`
/// receives the outcome. No daemon is involved.
fn start_toast_shot(shot: Shot, slot: Rc<RefCell<Option<Result<()>>>>, cx: &mut App) -> Result<()> {
    let window_size = shot.view.window_size();
    let (width, height) = window_size;
    let bounds = Bounds::centered(None, size(px(width.into()), px(height.into())), cx);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                show: false,
                ..Default::default()
            },
            move |window, cx| {
                show_cloaked(window, window_size);
                cx.new(ToastShot::new)
            },
        )
        .context("opening the window")?;
    let address = handle.update(cx, |_, window, _| win32::window_address(window))??;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(LOAD_WAIT).await;
        let result = capture(shot.out, address, &Mutex::new(None)).await;
        *slot.borrow_mut() = Some(result);
        cx.update(|cx| cx.quit());
    })
    .detach();
    Ok(())
}

/// Opens the phone's root over a phone-shape root view in a cloaked,
/// phone-sized window, its content inside a phone's insets, with "box"
/// answering as its one saved host; once Home lists the fixture's rows,
/// captures it and quits. `slot` receives the outcome.
fn start_phone_home_shot(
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
        .open_window(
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

/// Opens the fixture's working session the `view` shows over Home, checks
/// its Chat page draws the fixture's rows, and drives the composer the
/// view's own shot edits.
async fn open_phone_session(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let opened = handle.update(cx, |phone, _, cx| {
        phone.open_session_on(PHONE_SHEET_SESSION, cx)
    })?;
    if !opened {
        bail!("the phone-session view's Home does not list {PHONE_SHEET_SESSION}");
    }
    cx.background_executor().timer(DRIVE_WAIT).await;
    let toggle = handle.update(cx, |phone, _, cx| phone.session_toggle(cx))?;
    if toggle != Some("Terminal") {
        bail!("the phone-session view's toggle reads {toggle:?}, not Terminal");
    }
    let rows = handle.update(cx, |phone, _, cx| {
        phone
            .root()
            .read(cx)
            .phone_chat_display_rows(PHONE_SHEET_SESSION)
            .len()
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

/// The line the `phone-linear` shot's shell prints under its screen, naming
/// [`PHONE_LINEAR_ISSUE`].
const PHONE_LINEAR_LINE: &str = "see RT-12 for the fix";
/// The issue the `phone-linear` shot's card shows.
const PHONE_LINEAR_ISSUE: &str = "RT-12";
/// The title the `phone-linear-title` shot gives its session, whose host
/// knows the team RT.
const PHONE_TITLE_LINE: &str = "RT-12 Fix the login loop";
/// The title of [`PHONE_LINEAR_ISSUE`]'s copy.
const PHONE_LINEAR_TITLE: &str = "Phone card as a bottom sheet";

/// The screen session `session_id`'s scrollback replays in `view`: the
/// `phone-linear` shot's shell prints [`PHONE_LINEAR_LINE`] under its
/// screen.
fn scrollback_screen(view: View, session_id: &str) -> String {
    let screen = screen_for(session_id);
    if view == View::PhoneLinear && session_id == PHONE_TERMINAL_SESSION {
        format!("{screen}\r\n{PHONE_LINEAR_LINE}")
    } else {
        screen
    }
}

/// The Linear context of the `phone-linear` and Plan detail shots' host: a
/// key, workspace `acme` and the team `RT`.
fn phone_linear_context() -> DaemonMessage {
    DaemonMessage::LinearContext {
        team_keys: vec!["RT".to_owned()],
        workspace: Some("acme".to_owned()),
        key_configured: true,
    }
}

/// The `phone-linear` shot host's answer to the card's ask: a fresh copy
/// of [`PHONE_LINEAR_ISSUE`], In Progress, High, with every field set.
fn phone_linear_issues(now: DateTime<Utc>) -> DaemonMessage {
    let issue = protocol::LinearIssue {
        identifier: PHONE_LINEAR_ISSUE.to_owned(),
        title: PHONE_LINEAR_TITLE.to_owned(),
        url: format!("https://linear.app/acme/issue/{PHONE_LINEAR_ISSUE}"),
        state: Some(protocol::LinearState {
            name: "In Progress".to_owned(),
            kind: protocol::LinearStateKind::Started,
            color: "#f2c94c".to_owned(),
        }),
        priority: 2,
        priority_label: "High".to_owned(),
        project: Some("Mobile app".to_owned()),
        releases: vec!["vNext".to_owned()],
        assignee: Some("Ada Lovelace".to_owned()),
        updated_at: Some(now - chrono::Duration::hours(3)),
        completed_at: None,
        fetched_at: now,
        stale: false,
    };
    DaemonMessage::LinearIssues {
        issues: vec![issue],
    }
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

/// Checks the `phone-session-sheet` view's sheet shows its prompt's card.
fn check_phone_session_sheet(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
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

/// The copies-folder path of a fetch of `host_path` from the shot's host.
fn shot_phone_local_path(host_path: &str) -> String {
    format!("{SHOT_TAILNET_HOST}/root{host_path}")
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

/// The folder the `phone-browser` shot's browser opens at on "box".
const SHOT_BROWSE_PATH: &str = "/Users/builder/source/rustling-tulip";
/// The cursor of the `phone-browser` shot's second page.
const SHOT_BROWSE_CURSOR: &str = "page-2";
/// The rows the `phone-browser` shot's browser lists: both pages' entries,
/// the hidden ones left out.
const SHOT_BROWSE_ROWS: [&str; 10] = [
    "apps",
    "crates",
    "docs",
    "tools",
    "Cargo.lock",
    "Cargo.toml",
    "README.md",
    "deny.toml",
    "rt.ps1",
    "rust-toolchain.toml",
];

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

/// "box"'s answer to the `phone-browser` shot's host info request `id`: a
/// Mac.
fn shot_host_info(id: &str) -> DaemonMessage {
    DaemonMessage::HostInfo {
        id: id.to_owned(),
        os: protocol::HostOsKind::MacOs,
        home: Some("/Users/builder".to_owned()),
        roots: vec!["/".to_owned()],
    }
}

/// One entry of the `phone-browser` shot's listing, changed `hours` before
/// `now`.
fn shot_dir_entry(now: DateTime<Utc>, name: &str, size: Option<u64>, hours: i64) -> DirEntry {
    DirEntry {
        name: name.to_owned(),
        kind: if size.is_some() {
            PathKind::File
        } else {
            PathKind::Dir
        },
        size: size.unwrap_or(0),
        modified: Some((now - chrono::Duration::hours(hours)).timestamp_millis()),
        link: false,
        hidden: name.starts_with('.'),
    }
}

/// "box"'s answer to the `phone-browser` shot's listing `id`: the folders
/// and the first files with a cursor, then for that cursor the rest.
fn shot_dir_listing(now: DateTime<Utc>, id: &str, cursor: Option<&str>) -> DaemonMessage {
    let (entries, next_cursor) = if cursor == Some(SHOT_BROWSE_CURSOR) {
        (
            vec![
                shot_dir_entry(now, "deny.toml", Some(1_204), 24 * 40),
                shot_dir_entry(now, "rt.ps1", Some(48_310), 30),
                shot_dir_entry(now, "rust-toolchain.toml", Some(96), 24 * 400),
            ],
            None,
        )
    } else {
        (
            vec![
                shot_dir_entry(now, ".git", None, 1),
                shot_dir_entry(now, "apps", None, 2),
                shot_dir_entry(now, "crates", None, 5),
                shot_dir_entry(now, "docs", None, 26),
                shot_dir_entry(now, "tools", None, 24 * 9),
                shot_dir_entry(now, ".gitignore", Some(312), 24 * 60),
                shot_dir_entry(now, "Cargo.lock", Some(184_532), 3),
                shot_dir_entry(now, "Cargo.toml", Some(4_820), 3),
                shot_dir_entry(now, "README.md", Some(12_406), 24 * 3),
            ],
            Some(SHOT_BROWSE_CURSOR.to_owned()),
        )
    };
    DaemonMessage::DirListing {
        id: id.to_owned(),
        path: SHOT_BROWSE_PATH.to_owned(),
        entries,
        next_cursor,
        error: None,
    }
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

/// Opens the root view in a cloaked window that is never activated.
fn open_window(
    deps: RootDeps,
    window_size: (u16, u16),
    cx: &mut App,
) -> Result<WindowHandle<RootView>> {
    let (width, height) = window_size;
    let bounds = Bounds::centered(None, size(px(width.into()), px(height.into())), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // gpui activates any window it shows, so it opens hidden and
            // `show_cloaked` shows it.
            focus: false,
            show: false,
            ..Default::default()
        },
        move |window, cx| {
            show_cloaked(window, window_size);
            cx.new(|cx| RootView::with_transport(deps, window, cx))
        },
    )
    .context("opening the window")
}

/// Waits for the fixture to draw, drives the window to the view, checks it
/// got there, then captures it on a thread of its own.
async fn drive_and_capture(
    handle: WindowHandle<RootView>,
    shot: &Shot,
    address: usize,
    cx: &mut AsyncApp,
    failure: &Mutex<Option<anyhow::Error>>,
) -> Result<()> {
    let view = shot.view;
    let sample = shot.viewer_sample();
    cx.background_executor().timer(LOAD_WAIT).await;
    for step in 0..view.steps() {
        cx.update_window(handle.into(), |_, window, cx| {
            drive(view, step, address, &sample, window, cx)
        })??;
        cx.background_executor().timer(DRIVE_WAIT).await;
    }
    let reached = handle.update(cx, |root, _, _| view.reached(root))?;
    if !reached {
        bail!("the input for the {} view did not open it", view.name());
    }
    check_daemon(failure)?;
    capture(shot.out.clone(), address, failure).await
}

/// Writes the window at `address` to `out`, on a thread of its own.
async fn capture(
    out: PathBuf,
    address: usize,
    failure: &Mutex<Option<anyhow::Error>>,
) -> Result<()> {
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .name("capture".to_owned())
        .spawn(move || {
            if tx.send(win32::write_settled(address, &out)).is_err() {
                tracing::warn!("the capture finished after the app stopped waiting");
            }
        })
        .context("starting the capture thread")?;
    let settled = rx
        .await
        .context("the capture thread ended without an answer")??;
    check_daemon(failure)?;
    if !settled {
        tracing::warn!("the window kept changing; wrote its last capture");
    }
    Ok(())
}

/// The features the fake local daemon lists for `view`.
fn local_features(view: View) -> Vec<String> {
    let mut features = vec![
        protocol::FEATURE_AGENT_COMMANDS.to_owned(),
        protocol::FEATURE_FILE_TAIL.to_owned(),
        protocol::FEATURE_DEFAULT_SHELL.to_owned(),
        protocol::FEATURE_AGENT_USER_HOOKS.to_owned(),
        protocol::FEATURE_ACCOUNTS.to_owned(),
        protocol::FEATURE_ACCOUNT_SPEND_CREDITS.to_owned(),
    ];
    // Only the gates shot lists the gate feature, so the other views keep
    // no Gates item or footer pill.
    if view == View::Gates {
        features.push(protocol::FEATURE_GATE_STATE.to_owned());
    }
    // Only the costs shot lists costs, so the other views keep the
    // Dashboard header's API-equiv figure.
    if view == View::Costs {
        features.push(protocol::FEATURE_COSTS.to_owned());
    }
    // Only the Plan and the By repo shots list the board, so the other
    // views' rail keeps no Plan button.
    if view.shows_plan() || matches!(view, View::DashboardRepo | View::DashboardRepoNarrow) {
        features.push(protocol::FEATURE_PLAN_BOARD.to_owned());
    }
    // Only the dispatch and subagents shots list runs, so the other views
    // list none and no run leaf appears under their repos.
    if matches!(view, View::Dispatch | View::DispatchLog | View::Subagents) {
        features.push(protocol::FEATURE_DISPATCH_RUNS.to_owned());
    }
    if view == View::SettingsLinear {
        features.push(protocol::FEATURE_LINEAR_SETTINGS.to_owned());
    }
    // Only the phone's update-host shots' host can update on request.
    if matches!(view, View::PhoneUpdateHost | View::PhoneUpdateHostBreaks) {
        features.push(protocol::FEATURE_REMOTE_UPDATE.to_owned());
    }
    // Only the perf shot's This PC reports CPU and RAM.
    if view == View::Perf {
        features.push(protocol::FEATURE_PERF_MONITOR.to_owned());
    }
    // Only the draft shot's host can pull, send and clear a draft.
    if view == View::ChatDraftClear {
        features.push(protocol::FEATURE_CHAT_DRAFT.to_owned());
        features.push(protocol::FEATURE_CHAT_CLEAR_DRAFT.to_owned());
    }
    features
}

/// Switches pane `p1` to its chat, which opens in Compact and follows its
/// bottom.
fn open_chat(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| root.toggle_pane_view("p1", window, cx));
    Ok(())
}

/// Switches the pane following the `dispatch-log` shot's run to its log.
fn show_run_log(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.set_pane_transcript_view(SHOT_RUN_PANE, TranscriptView::Log, cx);
    });
    Ok(())
}

/// Sends the input that opens `view`: a keystroke dispatched in the window,
/// or, where no key opens it, a click posted to the window at `address`;
/// the `viewer` view opens a viewer tab of `sample` at a line, as a link
/// does. `step` counts the rounds of [`View::steps`].
#[expect(
    clippy::too_many_lines,
    reason = "a flat exhaustive match over the views"
)]
fn drive(
    view: View,
    step: usize,
    address: usize,
    sample: &Path,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    match view {
        View::Main
        | View::MainCompact
        | View::MainTabs
        | View::MainNarrow
        | View::MultiHost
        | View::SafeStart
        | View::PanesAccent
        | View::UpdateCountdown
        | View::Dispatch
        | View::Subagents
        | View::Exited
        | View::Abandoned
        | View::EmptyMain
        | View::FirstConnect
        | View::Toast
        | View::PhoneHome
        | View::PhoneHomeSorted
        | View::PhoneHomeHosts
        | View::PhoneUpdateHost
        | View::PhoneUpdateHostBreaks
        | View::PhoneHomeLinear
        | View::PhoneSheet
        | View::PhoneSession
        | View::PhoneSessionSheet
        | View::PhoneComposerEdit
        | View::PhoneTerminal
        | View::PhoneLinear
        | View::PhoneLinearTitle
        | View::PhoneSettings
        | View::PhoneSettingsAppearance
        | View::PhoneSettingsKeys
        | View::PhoneSettingsKeyEdit
        | View::PhoneSettingsReplies
        | View::PhoneSettingsReplyGroup
        | View::PhoneSpawn
        | View::PhoneSpawnTarget
        | View::PhoneSpawnAdvanced
        | View::PhoneViewer
        | View::PhoneViewerMd
        | View::PhoneBrowser
        | View::PhoneIpad
        | View::PhoneIpadPortrait
        | View::PhoneIpadCollapsed
        | View::PhoneLandscapeHome
        | View::PhoneLandscapeTerminal
        | View::PhonePairing => Ok(()),
        View::DispatchLog => show_run_log(window, cx),
        View::PanesAccentChosen => drive_panes_accent_chosen(step, window, cx),
        View::Accounts => open_accounts(window, cx),
        View::Gates => show_gates(window, cx),
        View::Costs => open_costs(window, cx),
        View::Plan | View::PlanEmpty | View::PlanError => open_plan(window, cx),
        View::PlanBacklog => open_plan_backlog(window, cx),
        View::PlanDetail | View::PlanDetailNarrow => open_plan_detail(window, cx),
        View::Perf => open_perf_menu(window, cx),
        View::HostRebind => drive_host_rebind(step, window, cx),
        View::OpenShell => open_shell(window, cx),
        View::SourceControl => {
            let y = (SOURCE_CONTROL_ITEM + 0.5) * RAIL_ITEM_HEIGHT;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the rail's middle lies within a few hundred logical pixels"
            )]
            let at = ((RAIL_WIDTH / 2.0).round() as i32, y.round() as i32);
            win32::click(address, at)
        }
        View::Diff => press("ctrl-3", window, cx),
        View::Settings => press("ctrl-,", window, cx),
        View::SettingsClaude | View::SettingsHosts => drive_claude_page(step, address, window, cx),
        View::SettingsSounds => drive_settings_sounds(window, cx),
        View::SettingsToastPosition => drive_settings_toast_position(window, cx),
        View::SettingsAccounts => drive_settings_accounts(step, address, window, cx),
        View::SettingsAccountsRows => drive_settings_accounts(0, address, window, cx),
        View::Spawn => {
            press("ctrl-shift-n", window, cx)?;
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| root.open_spawn_target_list(window, cx));
            Ok(())
        }
        View::SpawnHosts => press("ctrl-shift-n", window, cx),
        View::Jump => press("ctrl-shift-p", window, cx),
        View::Dashboard if step == 1 => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| {
                root.toggle_dashboard_drawer(DRAWER_SESSION, cx);
            });
            Ok(())
        }
        View::Dashboard
        | View::DashboardCompact
        | View::DashboardRepo
        | View::DashboardRepoNarrow => {
            let y = (DASHBOARD_ITEM + 0.5) * RAIL_ITEM_HEIGHT;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the rail's middle lies within a few hundred logical pixels"
            )]
            let at = ((RAIL_WIDTH / 2.0).round() as i32, y.round() as i32);
            win32::click(address, at)
        }
        View::Viewer => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            let path = sample.to_string_lossy().into_owned();
            root.update(cx, |root, _| root.open_viewer(&path, Some(VIEWER_LINE)));
            Ok(())
        }
        View::ViewerMd => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            let path = sample.to_string_lossy().into_owned();
            root.update(cx, |root, _| root.open_viewer(&path, None));
            Ok(())
        }
        View::Connections => open_picker(window, cx),
        View::UpdateHost | View::UpdateHostBreaks => open_update_host(window, cx),
        View::ConnectionsScanError => open_picker_over(Arc::new(ShotPeersFailed), window, cx),
        View::Themes => drive_themes(step, window, cx),
        View::ThemesEdit => drive_themes_edit(step, window, cx),
        View::ConnectionsSsh => drive_connections_ssh(step, window, cx),
        View::Menu => open_menu(window, cx),
        View::Update => drive_update(step, address, window, cx),
        View::UpdateNotes => drive_update_notes(step, window, cx),
        View::SettingsDashboard => drive_settings_dashboard(step, address, window, cx),
        View::SettingsLinear => drive_settings_linear(step, window, cx),
        View::Chat if step == 2 => win32::wheel_down(address, CHAT_TAIL_POINT, CHAT_TAIL_NOTCHES),
        View::ChatCompact | View::ChatModelPicker | View::ChatBtw => open_chat(window, cx),
        View::ChatDraftClear if step == 0 => open_chat(window, cx),
        View::ChatDraftClear => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| {
                root.arm_draft_clear("s-petal");
                cx.notify();
            });
            Ok(())
        }
        View::Chat => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| {
                if step == 0 {
                    root.toggle_pane_view("p1", window, cx);
                } else {
                    root.toggle_stretchtext("s-petal", "a1", CHAT_OPEN_STRETCH, cx);
                    root.toggle_chat_card("s-petal", "t3", cx);
                    root.toggle_chat_tail("s-petal", "t3", 0, FOOTER_LOG, cx);
                }
            });
            Ok(())
        }
        View::Summary => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| {
                if step == 0 {
                    root.set_pane_view("p1", PaneView::Summary, window, cx);
                } else {
                    root.toggle_summary_line("s-petal", SUMMARY_OPEN_LINE, cx);
                }
            });
            Ok(())
        }
    }
}

/// Step `step` of the `panes-accent-chosen` shot: opens the jump palette,
/// then types the Periwinkle pane's label and presses Enter, which focuses
/// it through the tab's own focus. A click cannot do it: the cloaked window
/// never becomes active, so a press on a pane raises no focus event for the
/// tab to record.
fn drive_panes_accent_chosen(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    if step == 0 {
        return press("ctrl-shift-p", window, cx);
    }
    for c in "periwinkle".chars() {
        press(&c.to_string(), window, cx)?;
    }
    press("enter", window, cx)
}

/// Step `step` of the `host-rebind` shot: opens the jump palette, then runs
/// its `Rebind box's sessions…` row, which opens the dialog over "box".
fn drive_host_rebind(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    if step == 0 {
        return press("ctrl-shift-p", window, cx);
    }
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.quick_jump_set_query(SHOT_REBIND_QUERY, window, cx);
    });
    press("enter", window, cx)
}

/// The stand-in installer the `update` shot's ready update holds open,
/// beside the layout file.
const SHOT_INSTALLER: &str = "rustling-tulip-0.99.0-setup.exe";

/// Where the `update` shot's wheel turns: inside Settings' General page.
const SETTINGS_PAGE_POINT: (i32, i32) = (560, 300);
/// A point on the `chat` shot's rows, under the Tail box, and how far the
/// wheel turns there to bring the box into view.
const CHAT_TAIL_POINT: (i32, i32) = (660, 155);
const CHAT_TAIL_NOTCHES: i16 = -3;
/// Enough wheel notches to reach a Settings page's end.
const SETTINGS_PAGE_NOTCHES: i16 = 40;

/// Step `step` of the `settings-claude` and `settings-hosts` shots: Settings
/// opens with the keyboard on its tab list, where Down walks the tabs to the
/// last, Claude; then (`settings-claude` only) the wheel takes the page to
/// its end, where the Hooks section is drawn whole.
fn drive_claude_page(step: usize, address: usize, window: &mut Window, cx: &mut App) -> Result<()> {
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
fn drive_update(step: usize, address: usize, window: &mut Window, cx: &mut App) -> Result<()> {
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
fn drive_update_notes(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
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
fn drive_settings_dashboard(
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
fn shot_summary_test(request_id: Option<String>) -> DaemonMessage {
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
fn drive_settings_linear(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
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
fn shot_settings_status(view: View) -> Option<DaemonMessage> {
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
fn shot_linear_test(request_id: Option<String>) -> DaemonMessage {
    DaemonMessage::LinearTest {
        workspace_name: Some("Leftos".to_owned()),
        team_keys: vec!["RT".to_owned(), "YAAT".to_owned()],
        error: None,
        request_id,
    }
}

/// The notes every update shot's offer and changelog answer carry.
const SHOT_NOTES: &str = "## v0.99.0\n\n### Added\n\n- A What's new button on the update notices shows what changed since the version you had.\n\n### Fixed\n\n- Remote hosts keep their own cleanup and launch notices across a reconnect.";

/// An updater whose every check finds 0.99.0 ready at `installer` in the
/// `update` shot and nothing in any other, which starts nothing and has no
/// last result.
struct ShotUpdater {
    installer: PathBuf,
    /// Whether a check finds the update: only the `update` shot's does.
    offers: bool,
    /// What a release check finds: only the `update-host-breaks` shot's
    /// finds anything, and only that shot's updater is active, so its
    /// dialog runs the check.
    breaks: Option<BreaksOffer>,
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
fn open_menu(window: &mut Window, cx: &mut App) -> Result<()> {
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

/// Step `step` of the `settings-accounts` shot, and the whole of the
/// `settings-accounts-rows` one (step 0 alone): Settings on its Accounts
/// tab, then the wheel down the page to the auto-switch block. The tab list's
/// position depends on the host's feature list and the agents it offers, so
/// the tab is chosen by name rather than walked to with Down.
fn drive_settings_accounts(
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

fn drive_settings_sounds(window: &mut Window, cx: &mut App) -> Result<()> {
    for key in ["ctrl-,", "down", "tab", "tab", "tab", "enter"] {
        press(key, window, cx)?;
    }
    Ok(())
}

/// Opens Settings and searches for the Toast position row, which the search
/// scrolls into view on the Notifications tab and outlines.
fn drive_settings_toast_position(window: &mut Window, cx: &mut App) -> Result<()> {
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

fn press(key: &str, window: &mut Window, cx: &mut App) -> Result<()> {
    let keystroke = Keystroke::parse_with_os(key, cx.platform_info().os)
        .map_err(|err| anyhow!("parsing the keystroke {key}: {err:?}"))?;
    window.dispatch_keystroke(keystroke, cx);
    Ok(())
}

/// An opener that opens nothing: the shot never leaves its window.
struct NoOpener;

impl Opener for NoOpener {
    fn url(&self, _url: &str) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn scheme_registered(&self, _scheme: &str) -> bool {
        false
    }

    fn linear_app(&self, _url: &str) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn vscode(&self, _path: &Path, _line: u32, _column: u32) -> Result<(), OpenFailure> {
        Err(OpenFailure::Failed("the shot opens nothing".to_owned()))
    }

    fn vscode_folder(&self, _paths: &[PathBuf]) -> Result<(), OpenFailure> {
        Err(OpenFailure::Failed("the shot opens nothing".to_owned()))
    }

    fn vscode_workspace(&self, _path: &Path) -> Result<(), OpenFailure> {
        Err(OpenFailure::Failed("the shot opens nothing".to_owned()))
    }

    fn default_app(&self, _path: &Path) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn page(&self, _path: &Path, _suffix: &str) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn reveal(&self, _path: &Path) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn mapped_unc_hosts(&self) -> Vec<String> {
        Vec::new()
    }

    fn is_dangerous_type(&self, _extension: &str) -> bool {
        true
    }

    fn existing(&self, _reading: &Path) -> Option<Result<PathBuf, String>> {
        None
    }

    /// The shot's fake paths count as present, so its menus draw their open
    /// rows enabled.
    fn path_exists(&self, _path: &Path) -> bool {
        true
    }

    fn is_file(&self, _path: &Path) -> bool {
        true
    }
}

/// A notifier that shows nothing and reports notifications on.
struct NoNotifier;

impl Notifier for NoNotifier {
    fn notify(&self, _title: &str, _body: &str, _silent: bool, _launch: Option<&str>) {}

    fn state(&self) -> NotifyState {
        NotifyState::On
    }

    fn suppressed(&self) -> bool {
        false
    }

    fn user_busy(&self) -> bool {
        false
    }
}

/// A login launch that is off and never touches the registry.
struct NoAutostart;

impl Autostart for NoAutostart {
    fn get(&self) -> Result<bool, String> {
        Ok(false)
    }

    fn set(&self, _enabled: bool) -> Result<(), String> {
        Ok(())
    }
}

/// What the fake daemon holds at connect.
struct Fixture {
    repos: DaemonMessage,
    workspaces: DaemonMessage,
    sessions: Vec<SessionSnapshot>,
    tabs: DaemonMessage,
    keep_awake: DaemonMessage,
    attention: DaemonMessage,
}

impl Fixture {
    /// Two repos, a workspace of two more (a workspace member's own
    /// sessions would file under Detached), seven sessions, and two tabs
    /// (the first a split); the diff view adds a diff tab third. Every
    /// fixed message is parsed here, so a change to the wire shape fails
    /// before the window opens rather than mid-shot.
    fn build(view: View, now: DateTime<Utc>) -> Result<Self> {
        let mut repos = json!({
            "type": "repos",
            "repos": [
                { "id": TULIP, "name": TULIP, "path": TULIP_PATH, "default_branch": "main" },
                { "id": YAAT, "name": YAAT, "path": YAAT_PATH, "default_branch": "main" },
                { "id": DECK_SERVER, "name": DECK_SERVER, "path": DECK_SERVER_PATH, "default_branch": "main" },
                { "id": DECK_CLIENT, "name": DECK_CLIENT, "path": DECK_CLIENT_PATH, "default_branch": "main" },
            ],
        });
        if view.shows_plan() {
            for (at, colour) in ["#88c0d0", "#d0a0e0", "#ebcb8b"].into_iter().enumerate() {
                repos["repos"][at]["appearance"] = json!({ "accent_color": colour });
            }
        }
        let repos = parse_message(repos).context("the fixture's repos")?;
        let workspaces = parse_message(json!({
            "type": "workspaces",
            "workspaces": [
                { "id": WORKSPACE, "name": WORKSPACE, "member_repo_ids": [DECK_SERVER, DECK_CLIENT] },
            ],
        }))
        .context("the fixture's workspaces")?;
        let mut rows = session_rows();
        if matches!(view, View::PanesAccent | View::PanesAccentChosen) {
            rows.extend(accent_rows());
        }
        if matches!(
            view,
            View::Dashboard
                | View::DashboardCompact
                | View::DashboardRepo
                | View::DashboardRepoNarrow
        ) {
            dashboard_rows(&mut rows);
        }
        if view == View::DashboardCompact {
            compact_rows(&mut rows);
        }
        if matches!(view, View::Subagents | View::MainTabs) {
            subagent_rows(&mut rows, now);
        }
        rows.extend(stopped_rows(view));
        if matches!(view, View::Main | View::MainTabs) {
            rows.push(issue_row());
        }
        let sessions = rows
            .into_iter()
            .map(|row| row.snapshot(now))
            .collect::<Result<Vec<_>>>()?;
        let mut tabs = vec![grid_tab("t-tulip", "tulip", &tulip_grid(view))];
        // The accent shots' four panes take p1 to p4, so their one tab is
        // the only one, and a second tab's panes cannot clash with them.
        if !matches!(view, View::PanesAccent | View::PanesAccentChosen) {
            tabs.push(grid_tab("t-yaat", "yaat", &yaat_grid()));
        }
        if view == View::Diff {
            tabs.push(json!({
                "id": DIFF_TAB,
                "name": DIFF_PATH,
                "content": {
                    "kind": "diff", "repo_id": TULIP, "path": DIFF_PATH,
                    "against": null, "worktree_path": PETAL_TREE,
                },
                "created_at": "2026-01-01T00:00:00Z",
            }));
        }
        // The empty-main and first-connect shots open no tab: the first draws
        // the main area's empty state, and the second the chooser over it.
        if matches!(view, View::EmptyMain | View::FirstConnect) {
            tabs.clear();
        }
        check_reply_shapes(now)?;
        if matches!(
            view,
            View::Dashboard
                | View::DashboardCompact
                | View::DashboardRepo
                | View::DashboardRepoNarrow
        ) {
            dashboard_facts(now)?;
            dashboard_tracks(now, view)?;
        }
        Ok(Self {
            repos,
            workspaces,
            sessions,
            tabs: parse_message(json!({ "type": "tabs", "tabs": tabs }))
                .context("the fixture's tabs")?,
            keep_awake: parse_message(json!({
                "type": "keep_awake_status", "enabled": true, "mode": "when_busy", "active": true,
            }))
            .context("the fixture's keep-awake status")?,
            attention: parse_message(json!({
                "type": "attention", "session_id": "s-recover", "reason": "awaiting_input",
            }))
            .context("the fixture's attention notice")?,
        })
    }
}

/// Parses `value` into the daemon message it names.
fn parse_message(value: Value) -> Result<DaemonMessage> {
    serde_json::from_value(value).context("a fake daemon message")
}

/// Builds and parses one sample of every reply the daemon builds per
/// request, so a shape change fails when the fixture is built rather than
/// mid-shot.
fn check_reply_shapes(now: DateTime<Utc>) -> Result<()> {
    for sample in [
        repo_status(TULIP, None),
        stashes(now, TULIP, None),
        commits(now, TULIP, 0, None),
        branches(TULIP),
    ] {
        parse_message(sample)?;
    }
    Ok(())
}

fn pane(id: &str, session: &str) -> GridNode {
    GridNode::Pane {
        pane_id: id.to_owned(),
        session_id: Some(session.to_owned()),
        host: None,
        follow: None,
    }
}

/// The `exited` shot's session: stopped with its child's exit code, in the
/// tulip tab's bottom pane.
const SHOT_EXITED: &str = "s-exited";

/// The `abandoned` shot's session: stopped and abandoned by a daemon
/// restart, with the prompt it was running, in that same pane.
const SHOT_ABANDONED: &str = "s-abandoned";

/// The tulip tab's bottom pane, which both stopped sessions take.
const SHOT_STOPPED_PANE: &str = "p2";

/// The Petal session above its shell; the `multi-host` shot shows "box"'s
/// session in the shell's place, the `exited` and `abandoned` shots their
/// stopped session's, and the `main-narrow` shot sets the Petal session,
/// its shell and an empty pane side by side, each too narrow for its
/// header's buttons.
fn tulip_grid(view: View) -> GridNode {
    if matches!(view, View::PanesAccent | View::PanesAccentChosen) {
        return GridNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(GridNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(pane("p1", "s-shell")),
                second: Box::new(pane("p2", "s-rose")),
            }),
            second: Box::new(GridNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(pane("p3", "s-periwinkle")),
                second: Box::new(pane("p4", "s-lilac")),
            }),
        };
    }
    if matches!(view, View::Dispatch | View::DispatchLog) {
        return GridNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            first: Box::new(pane("p1", "s-petal")),
            second: Box::new(GridNode::Pane {
                pane_id: SHOT_RUN_PANE.to_owned(),
                session_id: None,
                host: None,
                follow: Some(PaneFollow::DispatchRun {
                    run_id: SHOT_RUN.to_owned(),
                }),
            }),
        };
    }
    if view == View::Subagents {
        return GridNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            first: Box::new(pane("p1", "s-petal")),
            second: Box::new(GridNode::Pane {
                pane_id: SHOT_SUBAGENT_PANE.to_owned(),
                session_id: None,
                host: None,
                follow: Some(PaneFollow::Subagent {
                    session_id: "s-petal".into(),
                    agent_id: SHOT_SUBAGENT.into(),
                }),
            }),
        };
    }
    if view == View::MainNarrow {
        return GridNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.34,
            first: Box::new(pane("p1", "s-petal")),
            second: Box::new(GridNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(pane("p2", "s-shell")),
                second: Box::new(GridNode::Pane {
                    pane_id: "p5".to_owned(),
                    session_id: None,
                    host: None,
                    follow: None,
                }),
            }),
        };
    }
    let second = match view {
        View::Exited => pane(SHOT_STOPPED_PANE, SHOT_EXITED),
        View::Abandoned => pane(SHOT_STOPPED_PANE, SHOT_ABANDONED),
        _ if view.on_hosts() => GridNode::Pane {
            pane_id: "p2".to_owned(),
            session_id: Some(BOX_SESSION.to_owned()),
            host: Some(SHOT_TAILNET_HOST.to_owned()),
            follow: None,
        },
        _ => pane("p2", "s-shell"),
    };
    GridNode::Split {
        direction: SplitDirection::Vertical,
        ratio: 0.58,
        first: Box::new(pane("p1", "s-petal")),
        second: Box::new(second),
    }
}

/// The conversation `s-petal` runs, which dispatched the `dispatch` shot's
/// followed run.
const SHOT_PETAL_CONVERSATION: &str = "c-petal";

/// The `dispatch` shot's runs, both in worktrees of the tulip repo: the
/// followed one `s-petal` dispatched, working, metered, with a tier and a
/// dozen recent actions, which nests under it, and one no session
/// dispatched, which sits after the repo's sessions.
fn shot_dispatch_runs() -> Result<DaemonMessage> {
    parse_message(json!({
        "type": "dispatch_runs",
        "runs": [{
            "run_id": SHOT_RUN,
            "session_id": SHOT_PETAL_CONVERSATION,
            "title": "RT-139 Wire dispatch runs into the sidebar",
            "backend": "backend-flash",
            "tier": 2,
            "worktree": format!("{TULIP_PATH}.wt\\df9"),
            "main_checkout": TULIP_PATH,
            "run_dir": r"C:\runs\r-shot",
            "started_at": "2026-01-01T00:00:00Z",
            "status": "working",
            "metrics": { "input_tokens": 842_000, "output_tokens": 31_000, "cost_usd": 0.46 },
            "recent_actions": [
                "Read apps/native/src/sidebar.rs",
                "Read apps/native/src/drag.rs",
                "Grep \"DragPayload::\"",
                "Edit apps/native/src/drag.rs",
                "Edit apps/native/src/grid_view.rs",
                "Edit apps/native/src/tab_bar.rs",
                "Bash cargo fmt --all --check",
                "Bash cargo clippy -p rustling-tulip-native",
                "Edit apps/native/tests/ui/ui_sidebar_drag.rs",
                "Bash cargo nextest run -E 'test(/^drag::tests::/)'",
                "Bash cargo nextest run --test ui -E 'test(/^ui_sidebar_drag::/)'",
                "Bash prek run --files apps/native/src/drag.rs",
            ],
        }, {
            "run_id": "r-shot-solo",
            "title": "Trim the dispatch log",
            "backend": "backend-flash",
            "worktree": format!("{TULIP_PATH}.wt\\df12"),
            "main_checkout": TULIP_PATH,
            "run_dir": r"C:\runs\r-shot-solo",
            "started_at": "2026-01-01T00:05:00Z",
            "status": "working",
        }],
    }))
    .context("the fixture's dispatch runs")
}

/// The followed run's transcript in the `dispatch` shots: an answer, a read,
/// an edit, then four commands in a row (a format check run from a worktree,
/// a test run whose eight output lines collapse to five and a count, a lint
/// that failed and a status), and a final answer with a list and inline code.
fn shot_run_transcript() -> Vec<ChatEntry> {
    let tests = [
        "    Starting 184 tests across 1 binary",
        "        PASS [   0.412s] ui_sidebar::rows_grow_with_the_ui_text_size_and_clicks_still_hit_them",
        "        PASS [   0.412s] ui_sidebar::a_repo_row_with_a_summary_grows_by_two_offsets",
        "        PASS [   0.412s] ui_sidebar::sidebar_chips_grow_with_the_ui_text_size",
        "        PASS [   0.412s] ui_sidebar::the_view_switcher_fits_at_text_size_plus_four",
        "        PASS [   0.412s] ui_sidebar::containers_render_workspace_repo_shell_dir_detached_in_order",
        "        PASS [   0.412s] ui_sidebar::excluded_leaf_shows_the_marker_and_no_badge",
        "     Summary [  21.3s] 184 tests run: 184 passed",
    ]
    .join("\n");
    vec![
        ChatEntry::Answer {
            id: "t1".to_owned(),
            text: "I'll wire the runs into the sidebar, starting with the drag payload.".to_owned(),
            live: false,
        },
        chat_tool(
            "t2",
            "Read",
            ToolKind::Read,
            "apps/native/src/drag.rs",
            Some("pub enum DragPayload {\n    Session(SessionDrag),\n    Run(RunDrag),\n}"),
        ),
        chat_tool(
            "t3",
            "Edit",
            ToolKind::Other,
            "apps/native/src/sidebar.rs",
            Some("Updated sidebar.rs with 14 additions and 3 removals"),
        ),
        chat_tool(
            "t4",
            "Bash",
            ToolKind::Run,
            "cd X:/dev/tulip.wt/rt-139/tulip && cargo fmt --all --check",
            Some(""),
        ),
        chat_tool(
            "t5",
            "Bash",
            ToolKind::Run,
            "cargo nextest run -p rustling-tulip-native --test ui ui_sidebar",
            Some(&tests),
        ),
        chat_failed_tool(
            "t6",
            "Bash",
            "cargo clippy -p rustling-tulip-native -- -D warnings",
            "error: this expression creates a reference which is immediately dereferenced\n  --> apps/native/src/sidebar.rs:412:31",
        ),
        chat_tool(
            "t7",
            "Bash",
            ToolKind::Run,
            "git status --short",
            Some(" M apps/native/src/drag.rs\n M apps/native/src/sidebar.rs"),
        ),
        ChatEntry::Answer {
            id: "t8".to_owned(),
            text: "Runs now show under their repo:\n\n- `DragPayload::Run` carries the run id\n- `sidebar.rs` nests each run under its repo\n\nClippy still flags one `needless_borrow`, which I'll fix next.".to_owned(),
            live: false,
        },
    ]
}

/// [`chat_tool`] run as a command whose `result` is an error.
fn chat_failed_tool(id: &str, name: &str, summary: &str, result: &str) -> ChatEntry {
    let mut entry = chat_tool(id, name, ToolKind::Run, summary, Some(result));
    if let ChatEntry::Tool {
        result: Some(outcome),
        ..
    } = &mut entry
    {
        outcome.is_error = true;
    }
    entry
}

/// Gives `s-petal` the `subagents` shot's subagents, in tree order with the
/// first layer oldest first: a reviewer that was killed, then the followed
/// one running with a finished child under it.
fn subagent_rows(rows: &mut [Row], now: DateTime<Utc>) {
    let ago = |minutes| now - chrono::Duration::minutes(minutes);
    let subagents = json!([
        {
            "agent_id": "a3d00d02", "depth": 1, "agent_type": "code-reviewer",
            "description": "Review the diff", "model": "Sonnet 5.5", "state": "failed",
            "end_status": "killed", "started_at": ago(9), "finished_at": ago(8),
        },
        {
            "agent_id": SHOT_SUBAGENT, "depth": 1, "agent_type": "Explore",
            "description": "RT-139 Map the sidebar nesting", "model": "Opus 5.5", "effort": "high",
            "state": "running", "started_at": ago(3),
        },
        {
            "agent_id": "a2beef01", "parent_agent_id": SHOT_SUBAGENT, "depth": 2,
            "agent_type": "general-purpose", "description": "Read drag.rs", "model": "Opus 5.5",
            "state": "finished", "started_at": ago(2), "finished_at": ago(1),
        },
    ]);
    if let Some(Value::Object(extra)) = rows
        .iter_mut()
        .find(|row| row.id == "s-petal")
        .map(|row| &mut row.extra)
    {
        extra.insert("subagents".to_owned(), subagents);
    }
}

/// The followed subagent's transcript in the `subagents` shot: an answer, a
/// read, a search, then three commands in a row (a search run from a
/// worktree, a test run, and a doc test that failed), and a final answer
/// with a list and inline code.
fn shot_subagent_transcript() -> Vec<ChatEntry> {
    vec![
        ChatEntry::Answer {
            id: "t1".to_owned(),
            text: "I'll map how the sidebar nests rows, starting with sidebar.rs.".to_owned(),
            live: false,
        },
        chat_tool(
            "t2",
            "Read",
            ToolKind::Read,
            "apps/native/src/sidebar.rs",
            Some("pub struct Leaf {\n    pub depth: u8,\n    pub host_session: Option<String>,"),
        ),
        chat_tool(
            "t3",
            "Grep",
            ToolKind::Search,
            "nest_after",
            Some("apps/native/src/sidebar.rs\napps/native/src/subagents.rs"),
        ),
        chat_tool(
            "t4",
            "Bash",
            ToolKind::Run,
            "cd X:/dev/tulip.wt/rt-139/tulip && rg -n \"fn nest_after\" apps/native/src",
            Some("apps/native/src/sidebar.rs:2210:fn nest_after(leaves: &mut Vec<Leaf>, parent: &str) {"),
        ),
        chat_tool(
            "t5",
            "Bash",
            ToolKind::Run,
            "cargo nextest run -p rustling-tulip-native --lib sidebar::",
            Some("     Summary [   3.1s] 212 tests run: 212 passed"),
        ),
        chat_failed_tool(
            "t6",
            "Bash",
            "cargo test --doc -p rustling-tulip-native sidebar",
            "error[E0425]: cannot find value `leaves` in this scope\n --> apps/native/src/sidebar.rs:2204:5",
        ),
        ChatEntry::Answer {
            id: "t7".to_owned(),
            text: "The sidebar nests rows in two passes:\n\n- `nest_after` puts each subagent under its parent\n- `Leaf::depth` sets its indent\n\nThe failing doc test predates this work.".to_owned(),
            live: false,
        },
    ]
}

/// Whether the `dispatch` shots are drawn: the pane following the run
/// shows its header and transcript as `view`, and the sidebar lists the run.
fn dispatch_reached(root: &RootView, view: TranscriptView) -> bool {
    root.dispatch_view_header(SHOT_RUN_PANE).is_some()
        && root.pane_transcript_view(SHOT_RUN_PANE) == view
        && root
            .dispatch_view_lines(SHOT_RUN_PANE)
            .iter()
            .any(|line| line.starts_with("I'll "))
        && root
            .sidebar_containers()
            .iter()
            .flat_map(|container| &container.leaves)
            .any(|leaf| leaf.id == SHOT_RUN)
}

/// Whether the `subagents` shot is drawn: the pane following the running
/// subagent shows its header and a tool call, and the sidebar lists both the
/// subagent and the dispatch run nested under `s-petal`.
fn subagents_reached(root: &RootView) -> bool {
    let leaves: Vec<String> = root
        .sidebar_containers()
        .iter()
        .flat_map(|container| &container.leaves)
        .map(|leaf| leaf.id.clone())
        .collect();
    root.subagent_view_header(SHOT_SUBAGENT_PANE).is_some()
        && root
            .subagent_view_lines(SHOT_SUBAGENT_PANE)
            .iter()
            .any(|line| line.starts_with("I'll "))
        && leaves.iter().any(|id| id == SHOT_SUBAGENT)
        && leaves.iter().any(|id| id == SHOT_RUN)
}

/// The version the shot fixtures' remote host reports: older than this
/// client's, so its rows show their version and the "Behind" tag.
const REMOTE_BUILD_VERSION: &str = "0.9.0";

/// What the `multi-host` shot's "box" lists: one repo and its session, in
/// the `update-host` shot a second, idle one, and in the `host-rebind` shot
/// two more, so its dialog counts three active sessions.
struct RemoteFixture {
    repos: DaemonMessage,
    sessions: Vec<SessionSnapshot>,
}

impl RemoteFixture {
    fn build(view: View, now: DateTime<Utc>) -> Result<Self> {
        if view.is_phone() {
            return Self::phone_home(view, now);
        }
        let repos = parse_message(json!({
            "type": "repos",
            "repos": [
                { "id": BOX_REPO, "name": BOX_REPO, "path": BOX_REPO_PATH, "default_branch": "main" },
            ],
        }))
        .context("the box fixture's repos")?;
        let session = Row {
            id: BOX_SESSION,
            label: "Relay soak test",
            status: "working",
            members: json!([member(BOX_REPO, "main", BOX_REPO_PATH)]),
            minutes: 3,
            extra: json!({}),
        }
        .snapshot(now)?;
        let mut sessions = vec![session];
        if matches!(
            view,
            View::UpdateHost | View::UpdateHostBreaks | View::HostRebind
        ) {
            sessions.push(
                Row {
                    id: "b-docs",
                    label: "Docs pass",
                    status: "idle",
                    members: json!([member(BOX_REPO, "main", BOX_REPO_PATH)]),
                    minutes: 12,
                    extra: json!({}),
                }
                .snapshot(now)?,
            );
        }
        if view == View::HostRebind {
            sessions.push(
                Row {
                    id: "b-tests",
                    label: "Test sweep",
                    status: "working",
                    members: json!([member(BOX_REPO, "main", BOX_REPO_PATH)]),
                    minutes: 7,
                    extra: json!({}),
                }
                .snapshot(now)?,
            );
        }
        Ok(Self { repos, sessions })
    }

    /// The label the `phone-home` fixture's working session carries: the
    /// `phone-linear-title` and `phone-home-linear` shots title it after an
    /// issue its host knows.
    fn phone_working_label(view: View) -> &'static str {
        if matches!(view, View::PhoneLinearTitle | View::PhoneHomeLinear) {
            PHONE_TITLE_LINE
        } else {
            "Service worker cache"
        }
    }

    /// What the `phone-home` shot's "box" lists: two repos, the first with
    /// two sessions waiting, the longest waiting on a question whose three
    /// answers each carry a description and the other on a two-question
    /// prompt, the second with a working session and an idle one, which the
    /// `phone-terminal` view lists as a shell with no agent.
    fn phone_home(view: View, now: DateTime<Utc>) -> Result<Self> {
        let repos = parse_message(json!({
            "type": "repos",
            "repos": [
                { "id": BOX_REPO, "name": BOX_REPO, "path": BOX_REPO_PATH, "default_branch": "main" },
                { "id": PHONE_REPO, "name": PHONE_REPO, "path": PHONE_REPO_PATH, "default_branch": "main" },
            ],
        }))
        .context("the phone-home fixture's repos")?;
        let in_repo = |repo: &str, path: &str| json!([member(repo, "main", path)]);
        let question = json!({
            "pending_input": {
                "kind": "question",
                "questions": [{
                    "question": "Keep the newest copy or merge both?",
                    "header": "Migration",
                    "options": ["Keep newest", "Merge both", "Stop"],
                    "option_descriptions": [
                        "Drop every older copy and keep the newest migration.",
                        "Keep both copies and merge their steps into one file.",
                        "Stop the migration and leave the schema as it stands.",
                    ],
                    "multi_select": false,
                }],
            },
        });
        let plan = json!({
            "pending_input": {
                "kind": "question",
                "questions": [
                    {
                        "question": "Which release does the phone app ride?",
                        "header": "Release",
                        "options": ["vNext", "Hold"],
                        "multi_select": false,
                    },
                    {
                        "question": "Which checks gate it?",
                        "header": "Checks",
                        "options": ["fmt and clippy", "the full suite"],
                        "multi_select": true,
                    },
                ],
            },
        });
        let rows = [
            (
                BOX_SESSION,
                "Relay soak test",
                "awaiting_input",
                in_repo(BOX_REPO, BOX_REPO_PATH),
                2,
                question,
            ),
            (
                "b-plans",
                "Release plan check",
                "awaiting_input",
                in_repo(BOX_REPO, BOX_REPO_PATH),
                1,
                plan,
            ),
            (
                "b-pwa",
                Self::phone_working_label(view),
                "working",
                in_repo(PHONE_REPO, PHONE_REPO_PATH),
                4,
                json!({}),
            ),
            (
                PHONE_TERMINAL_SESSION,
                "Scrollback trim",
                "idle",
                in_repo(PHONE_REPO, PHONE_REPO_PATH),
                40,
                if matches!(view, View::PhoneTerminal | View::PhoneLinear) {
                    json!({ "agent": null })
                } else {
                    json!({})
                },
            ),
        ];
        let sessions = rows
            .into_iter()
            .map(|(id, label, status, members, minutes, extra)| {
                Row {
                    id,
                    label,
                    status,
                    members,
                    minutes,
                    extra,
                }
                .snapshot(now)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { repos, sessions })
    }

    /// What the `phone-home-hosts` shot's "lab" lists: one repo and its
    /// [`LAB_SESSIONS`], the first working and the rest idle, enough rows
    /// that Home's list scrolls far past "lab"'s header.
    fn phone_lab(now: DateTime<Utc>) -> Result<Self> {
        let repos = parse_message(json!({
            "type": "repos",
            "repos": [
                { "id": LAB_REPO, "name": LAB_REPO, "path": LAB_REPO_PATH, "default_branch": "main" },
            ],
        }))
        .context("the phone-home-hosts fixture's repos")?;
        let sessions = LAB_SESSIONS
            .iter()
            .zip(0..)
            .map(|(&(id, label), at)| {
                Row {
                    id,
                    label,
                    status: if at == 0 { "working" } else { "idle" },
                    members: json!([member(LAB_REPO, "main", LAB_REPO_PATH)]),
                    minutes: 3 + at,
                    extra: json!({}),
                }
                .snapshot(now)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { repos, sessions })
    }
}

/// The repo the `phone-home-hosts` shot's "lab" lists.
const LAB_REPO: &str = "tower";
const LAB_REPO_PATH: &str = r"D:\src\tower";
/// The sessions the `phone-home-hosts` shot's "lab" lists, as their ids and
/// labels.
const LAB_SESSIONS: [(&str, &str); 14] = [
    ("l-approach", "Approach sequencing"),
    ("l-arrivals", "Arrival board refresh"),
    ("l-atis", "ATIS text parser"),
    ("l-coords", "Coordinate grid fixes"),
    ("l-depart", "Departure slot planner"),
    ("l-flow", "Flow control limits"),
    ("l-gates", "Gate assignment rules"),
    ("l-handoff", "Sector handoff timing"),
    ("l-holds", "Holding pattern drawing"),
    ("l-metar", "METAR decoder update"),
    ("l-notam", "NOTAM feed retry"),
    ("l-radar", "Radar sweep smoothing"),
    ("l-runway", "Runway config switch"),
    ("l-squawk", "Squawk code allocator"),
];

/// The second repo the `phone-home` shot's "box" lists.
const PHONE_REPO: &str = "harbour";
const PHONE_REPO_PATH: &str = r"D:\src\harbour";

/// The METAR session beside the asking flight plan session.
fn yaat_grid() -> GridNode {
    GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio: 0.5,
        first: Box::new(pane("p3", "s-metar")),
        second: Box::new(pane("p4", "s-ask")),
    }
}

fn grid_tab(id: &str, name: &str, grid: &GridNode) -> Value {
    json!({
        "id": id,
        "name": name,
        "content": { "kind": "grid", "grid": grid },
        "created_at": "2026-01-01T00:00:00Z",
    })
}

fn member(repo: &str, branch: &str, tree: &str) -> Value {
    json!({ "repo_id": repo, "repo_name": repo, "branch": branch, "worktree_path": tree })
}

/// One session of the fixture: its status changed `minutes` ago, and
/// `extra` holds the snapshot fields past the common ones.
struct Row {
    id: &'static str,
    label: &'static str,
    status: &'static str,
    members: Value,
    minutes: i64,
    extra: Value,
}

impl Row {
    fn snapshot(self, now: DateTime<Utc>) -> Result<SessionSnapshot> {
        let since = now - chrono::Duration::minutes(self.minutes);
        let mut value = json!({
            "id": self.id,
            "label": self.label,
            "kind": "single",
            "members": self.members,
            "status": self.status,
            "status_since": since,
            "mode": "interactive",
            "started_at": since - chrono::Duration::minutes(40),
            "exit_code": null,
            "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": since },
            "recent_actions": [],
            "agent": "claude",
        });
        if let (Some(fields), Value::Object(extra)) = (value.as_object_mut(), self.extra) {
            fields.extend(extra);
        }
        serde_json::from_value(value).with_context(|| format!("the session fixture {}", self.id))
    }
}

fn session_rows() -> Vec<Row> {
    vec![
        Row {
            id: "s-petal",
            label: "Petal footer polish",
            status: "working",
            members: json!([member(TULIP, PETAL_BRANCH, PETAL_TREE)]),
            minutes: 2,
            extra: json!({
                "has_per_session_worktree": true,
                "worktree_paths": [PETAL_TREE],
                "terminal_title": "Petal footer polish",
                "conversation_id": SHOT_PETAL_CONVERSATION,
                "appearance": { "accent_color": "#a3be8c", "terminal_frame_color": "#a3be8c" },
            }),
        },
        Row {
            id: "s-shell",
            label: "pwsh",
            status: "idle",
            members: json!([member(TULIP, "main", TULIP_PATH)]),
            minutes: 4,
            extra: json!({ "mode": "plain_shell", "current_cwd": TULIP_PATH, "program_name": "pwsh" }),
        },
        Row {
            id: "s-recover",
            label: "Recover dialog keys",
            status: "awaiting_input",
            members: json!([member(TULIP, "feat/recover-keys", RECOVER_TREE)]),
            minutes: 6,
            extra: json!({ "has_per_session_worktree": true, "worktree_paths": [RECOVER_TREE] }),
        },
        Row {
            id: "s-review",
            label: "Review diff model",
            status: "idle",
            members: json!([member(TULIP, "main", TULIP_PATH)]),
            minutes: 1,
            extra: json!({}),
        },
        Row {
            id: "s-strip",
            label: "Flight strip layout",
            status: "spawning",
            members: json!([member(YAAT, "feat/strip-layout", YAAT_PATH)]),
            minutes: 0,
            extra: json!({}),
        },
        Row {
            id: "s-metar",
            label: "METAR parser fix",
            status: "idle",
            members: json!([member(YAAT, "main", YAAT_PATH)]),
            minutes: 25,
            extra: json!({ "background": true }),
        },
        Row {
            id: "s-ask",
            label: "Flight plan parser",
            status: "awaiting_input",
            members: json!([member(YAAT, "main", YAAT_PATH)]),
            minutes: 3,
            extra: json!({}),
        },
        Row {
            id: "s-proto",
            label: "Protocol v24 bump",
            status: "idle",
            members: json!([
                member(DECK_SERVER, "feat/proto-v24", DECK_SERVER_PATH),
                member(DECK_CLIENT, "feat/proto-v24", DECK_CLIENT_PATH),
            ]),
            minutes: 48,
            extra: json!({ "kind": "workspace", "workspace_id": WORKSPACE }),
        },
    ]
}

/// The Linear issue the `main` shot's issue session names.
const SHOT_ISSUE: &str = "RT-139";

/// The `main` shot's session whose label names a Linear issue of This PC's
/// team, which the sidebar draws as a state chip.
fn issue_row() -> Row {
    Row {
        id: "s-issue",
        label: "RT-139 hover card",
        status: "idle",
        members: json!([member(TULIP, "main", TULIP_PATH)]),
        minutes: 12,
        extra: json!({}),
    }
}

/// Whether `view` draws a title naming [`SHOT_ISSUE`], so This PC sends
/// [`shot_linear`]: a session, a subagent or a dispatch run's title.
fn shows_linear(view: View) -> bool {
    matches!(
        view,
        View::Main
            | View::MainTabs
            | View::Dashboard
            | View::DashboardCompact
            | View::DashboardRepo
            | View::DashboardRepoNarrow
            | View::Subagents
            | View::Dispatch
            | View::DispatchLog
    )
}

/// This PC's Linear context, with a key and the team `RT`, and its copy of
/// [`SHOT_ISSUE`], In Progress, which colour the chip's dot.
fn shot_linear(now: DateTime<Utc>) -> [DaemonMessage; 2] {
    let issue = protocol::LinearIssue {
        identifier: SHOT_ISSUE.to_owned(),
        title: "Hover card over terminal identifiers".to_owned(),
        url: format!("https://linear.app/acme/issue/{SHOT_ISSUE}"),
        state: Some(protocol::LinearState {
            name: "In Progress".to_owned(),
            kind: protocol::LinearStateKind::Started,
            color: "#f2c94c".to_owned(),
        }),
        priority: 2,
        priority_label: "High".to_owned(),
        project: Some("Linear links".to_owned()),
        releases: vec!["vNext".to_owned()],
        assignee: None,
        updated_at: Some(now),
        completed_at: None,
        fetched_at: now,
        stale: false,
    };
    [
        DaemonMessage::LinearContext {
            team_keys: vec!["RT".to_owned()],
            workspace: Some("acme".to_owned()),
            key_configured: true,
        },
        DaemonMessage::LinearIssues {
            issues: vec![issue],
        },
    ]
}

/// The session the `exited` and `abandoned` shots put in the tulip tab's
/// bottom pane in place of its shell: stopped with its child's exit code,
/// or left behind by a daemon restart with the prompt it was running.
fn stopped_rows(view: View) -> Vec<Row> {
    let row = |id: &'static str, label: &'static str, minutes: i64, extra: Value| Row {
        id,
        label,
        status: "stopped",
        members: json!([member(TULIP, "main", TULIP_PATH)]),
        minutes,
        extra,
    };
    match view {
        View::Exited => vec![row(
            SHOT_EXITED,
            "Footer pill spacing",
            9,
            json!({ "exit_code": 3 }),
        )],
        View::Abandoned => vec![row(
            SHOT_ABANDONED,
            "Flaky update test",
            7,
            json!({ "is_abandoned": true, "last_prompt": "fix the flaky update test" }),
        )],
        _ => Vec::new(),
    }
}

/// The three chosen accents the `panes-accent` and `panes-accent-chosen`
/// shots draw beside the Theme shell, each with the frame band the accent
/// picker stores with it.
fn accent_rows() -> Vec<Row> {
    let shell = |id: &'static str, label: &'static str, accent: &str| Row {
        id,
        label,
        status: "idle",
        members: json!([member(TULIP, "main", TULIP_PATH)]),
        minutes: 4,
        extra: json!({
            "mode": "plain_shell",
            "current_cwd": TULIP_PATH,
            "program_name": "pwsh",
            "user_label": label,
            "appearance": { "accent_color": accent, "terminal_frame_color": accent },
        }),
    };
    vec![
        shell("s-rose", "Rose", "#e7849b"),
        shell("s-periwinkle", "Periwinkle", "#8fb3f0"),
        shell("s-lilac", "Lilac", "#c9b8ff"),
    ]
}

/// Records `err` as the failure that stopped the fake daemon.
fn record_failure(failure: &Mutex<Option<anyhow::Error>>, err: anyhow::Error) {
    *failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(err);
}

/// Fails with the fake daemon's failure, if it stopped.
fn check_daemon(failure: &Mutex<Option<anyhow::Error>>) -> Result<()> {
    match failure
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        Some(err) => Err(err).context("the fake daemon stopped"),
        None => Ok(()),
    }
}

/// The daemon side of the shot: greets the view with the fixture, then
/// answers the requests the views make.
struct FakeDaemon {
    events: UnboundedSender<NetEvent>,
    /// The view the shot shows, which picks the chat's screen.
    view: View,
    now: DateTime<Utc>,
    failure: Arc<Mutex<Option<anyhow::Error>>>,
}

impl FakeDaemon {
    fn run(&self, fixture: &Fixture, commands: UnboundedReceiver<NetCommand>) {
        if let Err(err) = self.greet(fixture) {
            self.fail(err);
            return;
        }
        self.serve(commands);
    }

    /// As [`Self::run`], for a remote host on `target`: no handshake file,
    /// and only its repos and sessions.
    fn run_remote(
        &self,
        fixture: &RemoteFixture,
        target: &Target,
        commands: UnboundedReceiver<NetCommand>,
    ) {
        if let Err(err) = self.greet_remote(fixture, target) {
            self.fail(err);
            return;
        }
        self.serve(commands);
    }

    /// Answers the window's requests until it stops sending.
    fn serve(&self, mut commands: UnboundedReceiver<NetCommand>) {
        while let Some(command) = futures::executor::block_on(commands.next()) {
            let NetCommand::Send(msg) = command else {
                continue;
            };
            if self.view == View::PhoneTerminal
                && let ClientMessage::Resize { cols, rows, .. } = &*msg
            {
                // The shot's subscriber shows warnings only.
                tracing::warn!(
                    cols,
                    rows,
                    "phone-terminal shot: the terminal sized its PTY"
                );
            }
            let sent = self
                .answer(&msg)
                .and_then(|replies| replies.into_iter().try_for_each(|reply| self.send(reply)));
            if let Err(err) = sent {
                self.fail(err);
                return;
            }
        }
    }

    /// Records the error that stopped the daemon, so the shot fails with it
    /// instead of writing a PNG of a half-filled client.
    fn fail(&self, err: anyhow::Error) {
        tracing::error!("the fake daemon stopped: {err:#}");
        record_failure(&self.failure, err);
    }

    fn event(&self, event: NetEvent) -> Result<()> {
        self.events
            .unbounded_send(event)
            .map_err(|_| anyhow!("the window stopped listening"))
    }

    fn send(&self, msg: DaemonMessage) -> Result<()> {
        self.event(NetEvent::Message(Box::new(msg)))
    }

    /// The connection, the handshake and the lists a daemon sends first,
    /// then a finished review turn (unseen) and a session asking for input.
    fn greet(&self, fixture: &Fixture) -> Result<()> {
        let version = NATIVE_PROTOCOL_VERSIONS.first().copied().unwrap_or(1);
        let mut conn = Connection::new();
        conn.on_connecting();
        conn.on_socket_open(FAKE_PORT);
        let features = local_features(self.view);
        conn.on_welcome(version, features.clone(), None);
        conn.set_build_version(Some(env!("CARGO_PKG_VERSION").to_owned()));
        self.event(NetEvent::State(conn))?;
        self.event(NetEvent::Handshake(HandshakeInfo {
            port: FAKE_PORT,
            pid: FAKE_PID,
            protocol_version: version,
            build_version: env!("CARGO_PKG_VERSION").to_owned(),
        }))?;
        self.send(DaemonMessage::Welcome {
            protocol_version: version,
            supported_versions: vec![version],
            features,
            daemon_id: None,
            origin: None,
            build_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        })?;
        if self.view == View::Perf {
            self.send(shot_perf(self.now, 31.0, SHOT_GIB / 10 * 92, 32 * SHOT_GIB))?;
        }
        self.send(DaemonMessage::Agents {
            agents: agent_registry::descriptors(),
        })?;
        self.send(DaemonMessage::AgentSettings {
            settings: std::collections::BTreeMap::new(),
        })?;
        self.send(fixture.repos.clone())?;
        self.send(fixture.workspaces.clone())?;
        self.send(DaemonMessage::Sessions {
            sessions: fixture.sessions.clone(),
        })?;
        if shows_linear(self.view) {
            for msg in shot_linear(self.now) {
                self.send(msg)?;
            }
        }
        // A first connect is asked how to lay out its window in place of a
        // tab list, as `push_initial_state` sends it; a tab list would mark
        // the layout loaded under the chooser.
        if self.view == View::FirstConnect {
            self.send_layout_chooser(fixture)?;
        } else {
            self.send(fixture.tabs.clone())?;
        }
        if matches!(
            self.view,
            View::Dispatch | View::DispatchLog | View::Subagents
        ) {
            self.send(shot_dispatch_runs()?)?;
        }
        self.send(fixture.keep_awake.clone())?;
        self.send(DaemonMessage::DefaultShell {
            id: "pwsh".to_owned(),
            command: None,
        })?;
        if let Some(status) = shot_settings_status(self.view) {
            self.send(status)?;
        }
        if self.view == View::Gates {
            self.send(DaemonMessage::GateState {
                state: Some(Box::new(shot_gate_state(self.now))),
            })?;
        }
        if self.view == View::UpdateCountdown {
            self.send(DaemonMessage::HostUpdateScheduled {
                update_id: "u1".to_owned(),
                requested_by: "leftos-macbook".to_owned(),
                version: "0.12.0-alpha".to_owned(),
                seconds: 10,
            })?;
        }
        self.send(DaemonMessage::AgentCommands {
            commands: vec![AgentCommandEntry {
                agent: protocol::AgentId("claude".to_owned()),
                program: "claude".to_owned(),
                args: "--verbose".to_owned(),
                program_env: None,
            }],
        })?;
        self.finish_review_turn(fixture)?;
        self.send(fixture.attention.clone())
    }

    /// The first-connect shot's chooser: a client with no layout yet is
    /// asked how to lay out the sessions the daemon already runs, and one
    /// with sessions on offer is never answered with Start empty alone.
    fn send_layout_chooser(&self, fixture: &Fixture) -> Result<()> {
        self.send(DaemonMessage::LayoutInitRequired {
            has_legacy: false,
            active_session_count: u32::try_from(fixture.sessions.len()).unwrap_or(u32::MAX),
            clonable: Vec::new(),
        })
    }

    /// What a remote host on `target` sends first: its open connection,
    /// `Welcome`, its agents, then its repos and sessions. A tailnet host
    /// reports no handshake file.
    fn greet_remote(&self, fixture: &RemoteFixture, target: &Target) -> Result<()> {
        let version = NATIVE_PROTOCOL_VERSIONS.first().copied().unwrap_or(1);
        let mut conn = Connection::for_target(target.clone());
        conn.on_connecting();
        conn.on_socket_open(8787);
        // Only the update-host shot's "box" can update on request, only the
        // perf shot's reports CPU and RAM, and only the host-rebind shot's
        // lists its layouts.
        let features = match self.view {
            View::UpdateHost
            | View::UpdateHostBreaks
            | View::PhoneUpdateHost
            | View::PhoneUpdateHostBreaks => {
                vec![protocol::FEATURE_REMOTE_UPDATE.to_owned()]
            }
            View::Perf => vec![protocol::FEATURE_PERF_MONITOR.to_owned()],
            View::HostRebind | View::PhoneHomeSorted => {
                vec![protocol::FEATURE_HOST_LAYOUTS.to_owned()]
            }
            View::PhoneLinear | View::PhoneLinearTitle | View::PhoneHomeLinear => {
                vec![protocol::FEATURE_LINEAR_LINKS.to_owned()]
            }
            View::PhoneBrowser => vec![
                protocol::FEATURE_HOST_PATHS.to_owned(),
                protocol::FEATURE_HOST_BROWSE.to_owned(),
            ],
            _ => Vec::new(),
        };
        conn.on_welcome(version, features.clone(), None);
        conn.set_build_version(Some(REMOTE_BUILD_VERSION.to_owned()));
        self.event(NetEvent::State(conn))?;
        self.send(DaemonMessage::Welcome {
            protocol_version: version,
            supported_versions: vec![version],
            features,
            daemon_id: None,
            origin: None,
            build_version: Some(REMOTE_BUILD_VERSION.to_owned()),
        })?;
        if self.view == View::Perf {
            self.send(shot_perf(self.now, 87.4, 20 * SHOT_GIB, 64 * SHOT_GIB))?;
        }
        self.send(DaemonMessage::Agents {
            agents: agent_registry::descriptors(),
        })?;
        self.send(DaemonMessage::AgentSettings {
            settings: std::collections::BTreeMap::new(),
        })?;
        self.send(fixture.repos.clone())?;
        self.send(DaemonMessage::Sessions {
            sessions: fixture.sessions.clone(),
        })?;
        if matches!(
            self.view,
            View::PhoneLinear | View::PhoneLinearTitle | View::PhoneHomeLinear
        ) {
            self.send(phone_linear_context())?;
        }
        Ok(())
    }

    /// The review session works, then goes idle while nobody looks at it.
    fn finish_review_turn(&self, fixture: &Fixture) -> Result<()> {
        let review = fixture
            .sessions
            .iter()
            .find(|session| session.id == "s-review")
            .context("the fixture has no review session")?;
        for status in [
            protocol::SessionStatus::Working,
            protocol::SessionStatus::Idle,
        ] {
            let mut session = review.clone();
            session.status = status;
            session.status_since = Some(self.now);
            self.send(DaemonMessage::SessionUpdated {
                session,
                request_id: None,
            })?;
        }
        Ok(())
    }

    /// The replies to a `LoadChat` for `session_id` under `request_id`: the
    /// view's conversation, and the `chat` shots' running work.
    fn chat_load_replies(
        &self,
        session_id: &str,
        request_id: Option<String>,
    ) -> Vec<DaemonMessage> {
        if self.view.opens_session() && self.view != View::PhoneSessionSheet {
            return vec![phone_chat_reply(session_id, request_id)];
        }
        if self.view == View::PhoneSessionSheet {
            return vec![
                phone_chat_reply(session_id, request_id),
                DaemonMessage::ChatScreenChanged {
                    session_id: session_id.to_owned(),
                    screen: question_screen(),
                },
            ];
        }
        let screen = match self.view {
            View::Summary => permission_screen(),
            View::Chat => question_screen(),
            View::ChatModelPicker => model_picker_screen(),
            View::ChatBtw => btw_screen(),
            View::ChatDraftClear => ChatScreen {
                composer: ComposerState::Draft,
                prompt: None,
            },
            _ => ChatScreen {
                composer: ComposerState::Working,
                prompt: None,
            },
        };
        let mut replies = vec![
            chat_reply(session_id, request_id, screen),
            chat_work(self.now, session_id),
        ];
        if self.view == View::Chat {
            replies.push(chat_model(session_id));
        }
        replies
    }

    /// The replies to `msg`; requests the views do not need go unanswered.
    /// The Dashboard watch's replies. The phone's session page reads its
    /// session's context figure; the `chat` shot's s-petal already has one.
    fn watch_replies(&self) -> Result<Vec<DaemonMessage>> {
        let mut replies = vec![
            dashboard_facts(self.now)?,
            dashboard_tracks(self.now, self.view)?,
        ];
        if self.view.is_phone() {
            replies.push(phone_session_facts()?);
        }
        Ok(replies)
    }

    fn answer(&self, msg: &ClientMessage) -> Result<Vec<DaemonMessage>> {
        let reply = match msg {
            ClientMessage::LoadScrollback {
                session_id,
                request_id,
            } => DaemonMessage::Scrollback {
                session_id: session_id.clone(),
                data_b64: B64.encode(scrollback_screen(self.view, session_id)),
                truncated: false,
                request_id: request_id.clone(),
                forwarder_restarted: true,
            },
            ClientMessage::RepoStatus {
                repo_id,
                worktree_path,
                ..
            } => parse_message(repo_status(repo_id, worktree_path.as_deref()))?,
            ClientMessage::ListStashes {
                repo_id,
                worktree_path,
                ..
            } => parse_message(stashes(self.now, repo_id, worktree_path.as_deref()))?,
            ClientMessage::ListCommits {
                repo_id,
                offset,
                worktree_path,
                ..
            } => parse_message(commits(
                self.now,
                repo_id,
                *offset,
                worktree_path.as_deref(),
            ))?,
            ClientMessage::LoadChat {
                session_id,
                request_id,
            } => return Ok(self.chat_load_replies(session_id, request_id.clone())),
            ClientMessage::LoadSummary {
                session_id,
                request_id,
            } => summary_reply(session_id, request_id.clone()),
            ClientMessage::TailFile {
                session_id, path, ..
            } => DaemonMessage::FileTail {
                session_id: session_id.clone(),
                path: path.clone(),
                data_b64: B64.encode(FOOTER_LOG_TEXT),
                offset: 0,
                reset: true,
            },
            ClientMessage::GetFileSnapshot { .. } => file_snapshot(msg)?,
            ClientMessage::ListBranches { repo_id } => parse_message(branches(repo_id))?,
            ClientMessage::OpenViewerTab { id, path } => return viewer_opened(id, path),
            ClientMessage::OpenDashboardTab { id } => return dashboard_opened(id),
            ClientMessage::OpenCostsTab { id } => return costs_opened(id),
            ClientMessage::OpenPlanTab { id } => return plan_opened(id),
            ClientMessage::WatchPlan { on: true } => shot_plan(self.view, self.now)?,
            ClientMessage::GetPlanBacklog { .. } => shot_backlog(msg, self.now)?,
            ClientMessage::GetPlanIssue { .. } => return shot_plan_detail(msg, self.now),
            ClientMessage::WatchDashboard { on: true } => return self.watch_replies(),
            ClientMessage::GetSessionDetail {
                session_id,
                request_id,
            } => shot_session_detail(session_id, request_id.as_deref(), self.now)?,
            ClientMessage::TestSummary { request_id } => shot_summary_test(request_id.clone()),
            ClientMessage::TestLinear { request_id } => shot_linear_test(request_id.clone()),
            ClientMessage::GetLinearIssues { .. } if self.view == View::PhoneLinear => {
                phone_linear_issues(self.now)
            }
            ClientMessage::ListShellChoices => shot_shell_choices(),
            ClientMessage::GetHostInfo { id } => shot_host_info(id),
            ClientMessage::ListDir { id, cursor, .. } => {
                shot_dir_listing(self.now, id, cursor.as_deref())
            }
            ClientMessage::GetAgentUserHooks { agent, request_id } => {
                DaemonMessage::AgentUserHooks {
                    agent: agent.clone(),
                    state: protocol::UserHooksWire::On,
                    path: Some("C:\\Users\\you\\.claude\\settings.json".to_owned()),
                    error: None,
                    request_id: request_id.clone(),
                }
            }
            ClientMessage::ListAccounts { request_id } => {
                shot_accounts(self.now, request_id.clone())
            }
            ClientMessage::GateHistory { request_id } => {
                shot_gate_history(self.now, request_id.clone())
            }
            ClientMessage::GetCosts { request_id, .. } => shot_costs(self.now, request_id.clone()),
            ClientMessage::SuggestBranchName { target, request_id } => {
                DaemonMessage::BranchNameSuggestion {
                    target: target.clone(),
                    name: "feat/sidebar-density".to_owned(),
                    request_id: request_id.clone(),
                }
            }
            _ => return shot_reply(self.view, msg),
        };
        Ok(vec![reply])
    }
}

/// The `dispatch` shot's reply to a follow of its run's transcript, and the
/// `subagents` shot's to a follow of its subagent's; `None` for any other
/// message.
fn follow_reply(msg: &ClientMessage) -> Option<DaemonMessage> {
    let ClientMessage::FollowTranscript { source, request_id } = msg else {
        return None;
    };
    let entries = match source {
        protocol::TranscriptSource::DispatchRun { run_id } if run_id == SHOT_RUN => {
            shot_run_transcript()
        }
        protocol::TranscriptSource::Subagent {
            session_id,
            agent_id,
        } if session_id == "s-petal" && agent_id == SHOT_SUBAGENT => shot_subagent_transcript(),
        _ => return None,
    };
    Some(DaemonMessage::Transcript {
        source: source.clone(),
        entries,
        hidden: 0,
        request_id: request_id.clone(),
    })
}

/// The replies to the messages no other arm of [`FakeDaemon::answer`] takes:
/// a transcript to follow, and the host layouts the rebind dialog or the
/// `phone-home-sorted` view's Home asks for.
fn shot_reply(view: View, msg: &ClientMessage) -> Result<Vec<DaemonMessage>> {
    if let ClientMessage::ListHostLayouts { request_id } = msg {
        let reply = if view == View::PhoneHomeSorted {
            phone_sorted_layouts(request_id.as_deref())?
        } else {
            shot_host_layouts(request_id.as_deref())?
        };
        return Ok(vec![reply]);
    }
    Ok(follow_reply(msg).into_iter().collect())
}

/// The tab groups the `phone-home-sorted` view's Home shows, in order.
const PHONE_SORTED_GROUPS: [&str; 3] = ["Relay", "harbour", "Release"];

/// "box"'s answer to the `phone-home-sorted` view's `ListHostLayouts`: its
/// own layout, tab "Relay" splitting the relay and service-worker sessions,
/// a tab nobody named showing the scrollback session, which heads it by its
/// repo, and tab "Release" showing the plan check; and the laptop's layout.
fn phone_sorted_layouts(request_id: Option<&str>) -> Result<DaemonMessage> {
    let relay = GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio: 0.5,
        first: Box::new(pane("p-relay", BOX_SESSION)),
        second: Box::new(pane("p-pwa", PHONE_SHEET_SESSION)),
    };
    parse_message(json!({
        "type": "host_layouts",
        "host_name": "box",
        "layouts": [
            {
                "client_id": "client-box",
                "name": "box",
                "tabs": [
                    grid_tab("box-relay", "Relay", &relay),
                    grid_tab(
                        "box-unnamed",
                        "",
                        &pane("p-scrollback", PHONE_TERMINAL_SESSION),
                    ),
                    grid_tab("box-release", "Release", &pane("p-plans", "b-plans")),
                ],
            },
            {
                "client_id": "client-laptop",
                "name": "laptop",
                "tabs": [grid_tab("laptop-main", "Review", &pane("p-lap1", BOX_SESSION))],
            },
        ],
        "request_id": request_id,
    }))
    .context("the phone-home-sorted view's host layouts")
}

/// "box"'s answer to the rebind dialog's `ListHostLayouts`: the layout it
/// made itself, over two of its sessions, and the laptop's.
fn shot_host_layouts(request_id: Option<&str>) -> Result<DaemonMessage> {
    let own = GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio: 0.5,
        first: Box::new(pane("p-box1", BOX_SESSION)),
        second: Box::new(pane("p-box2", "b-tests")),
    };
    parse_message(json!({
        "type": "host_layouts",
        "host_name": "box",
        "layouts": [
            {
                "client_id": "client-box",
                "name": "box",
                "tabs": [grid_tab("box-main", "Relay", &own)],
            },
            {
                "client_id": "client-laptop",
                "name": "laptop",
                "tabs": [grid_tab("laptop-main", "Review", &pane("p-lap1", BOX_SESSION))],
            },
        ],
        "request_id": request_id,
    }))
    .context("the rebind dialog's host layouts")
}

/// The fake daemon's accounts at `now`, the mock's five: main in use, ops
/// and lab ready (lab's five-hour window near its limit), spare out of
/// rotation and fetched long ago, client signed out. Extra usage: main's
/// capped, ops' uncapped, lab's at its limit, spare's off; main and lab
/// hold prepaid credits, main reloading them and allowed to spend them.
fn shot_accounts(now: DateTime<Utc>, request_id: Option<String>) -> DaemonMessage {
    let window = |pct: f64, resets_in_minutes: Option<i64>| protocol::AccountUsageWindow {
        pct,
        resets_at: resets_in_minutes.map(|minutes| now + chrono::Duration::minutes(minutes)),
    };
    let extra = |used: f64, limit: Option<f64>| protocol::AccountExtraUsage {
        enabled: true,
        user_disabled: false,
        spend_limit_reached: false,
        limit,
        used: Some(used),
        currency: Some("USD".to_owned()),
        resets_at: Some(now + chrono::Duration::days(15)),
    };
    let prepaid = |amount_minor: i64, auto_reload: bool| protocol::AccountPrepaid {
        amount_minor,
        exponent: 2,
        currency: Some("USD".to_owned()),
        auto_reload: Some(auto_reload),
        fetched_at: Some(now - chrono::Duration::seconds(12)),
    };
    let account = |number: u32, alias: &str, five: f64, seven: f64| protocol::AccountSnapshot {
        number,
        email: format!("{alias}@example.com"),
        alias: Some(alias.to_owned()),
        organization_name: None,
        kind: protocol::AccountKind::Oauth,
        active: false,
        disabled: false,
        status: protocol::AccountUsageStatus::Ok,
        five_hour: Some(window(five, Some(140))),
        seven_day: Some(window(seven, Some(60 * 45))),
        model_limits: Vec::new(),
        extra_usage: None,
        prepaid: None,
        may_spend_credits: false,
        fetched_at: Some(now - chrono::Duration::seconds(12)),
        error: None,
    };
    let main = protocol::AccountSnapshot {
        active: true,
        model_limits: vec![protocol::AccountModelLimit {
            model: "Fable".to_owned(),
            pct: 37.0,
            resets_at: Some(now + chrono::Duration::minutes(60 * 45)),
        }],
        extra_usage: Some(extra(12.4, Some(50.0))),
        prepaid: Some(prepaid(102_003, true)),
        may_spend_credits: true,
        ..account(1, "main", 34.0, 41.0)
    };
    let ops = protocol::AccountSnapshot {
        extra_usage: Some(extra(1_284.5, None)),
        ..account(2, "ops", 12.0, 28.0)
    };
    let lab = protocol::AccountSnapshot {
        five_hour: Some(window(86.0, Some(55))),
        extra_usage: Some(protocol::AccountExtraUsage {
            spend_limit_reached: true,
            ..extra(20.0, Some(20.0))
        }),
        prepaid: Some(prepaid(0, false)),
        ..account(3, "lab", 86.0, 63.0)
    };
    let spare = protocol::AccountSnapshot {
        disabled: true,
        five_hour: Some(window(3.0, None)),
        fetched_at: Some(now - chrono::Duration::minutes(42)),
        extra_usage: Some(protocol::AccountExtraUsage {
            enabled: false,
            ..extra(0.0, None)
        }),
        ..account(4, "spare", 3.0, 9.0)
    };
    let client = protocol::AccountSnapshot {
        status: protocol::AccountUsageStatus::ReloginRequired,
        ..account(5, "client", 0.0, 0.0)
    };
    DaemonMessage::Accounts {
        accounts: vec![main, ops, lab, spare, client],
        auto: Some(shot_auto(now)),
        request_id,
    }
}

/// The fake daemon's auto-switch engine at `now`, running on the stock
/// rules with a fleet verdict that runs dry in two days.
fn shot_auto(now: DateTime<Utc>) -> protocol::AutoSwitchState {
    protocol::AutoSwitchState {
        enabled: true,
        threshold_pct: 85.0,
        hysteresis_pct: 5.0,
        cooldown_secs: 300,
        strategy: protocol::AutoSwitchStrategy::Best,
        rate_window_minutes: Some(60),
        paused_reason: None,
        warm_up_done: true,
        last_decision: None,
        fleet_verdict: Some(protocol::FleetVerdict {
            window: protocol::FleetWindow::SevenDay,
            members: 5,
            accounts: 5,
            remaining: 1.8,
            rate: 0.4,
            rate_window: protocol::FleetWindow::FiveHour,
            runs_dry: true,
            blocked_at: Some(now + chrono::Duration::days(2)),
            resumes_at: Some(now + chrono::Duration::days(3)),
            first_reset: Some(now + chrono::Duration::days(1)),
        }),
    }
}

/// The fake daemon's `GateHistory` reply to `request_id` at `now`: four
/// finished runs (an ok `cargo nextest run --workspace` in rustling-tulip,
/// a failed `dotnet test` in yaat, a timed-out run in claude-config and an
/// ok run that fell back from the remote pool), one running run, and five
/// seven-day summary rows.
#[expect(
    clippy::too_many_lines,
    reason = "one literal fixture, read top to bottom like the mock's state"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "a fixture's held seconds are far inside i64"
)]
fn shot_gate_history(now: DateTime<Utc>, request_id: Option<String>) -> DaemonMessage {
    use protocol::{GateCommandSummary, GateHistoryRun, GateRunState};
    let run = |pid: u32,
               command: &str,
               repo: &str,
               slot: Option<u32>,
               state: GateRunState,
               status: Option<i64>,
               ended: i64,
               held: f64| {
        let started = now
            - chrono::Duration::minutes(ended)
            - chrono::Duration::milliseconds((held * 1000.0) as i64);
        GateHistoryRun {
            command: command.to_owned(),
            cwd: Some(format!(r"X:\dev\{repo}")),
            repo: Some(repo.to_owned()),
            kind: "heavy".to_owned(),
            slot,
            remote: false,
            host: None,
            fallback: None,
            reason: None,
            pid,
            process_start: Some(started - chrono::Duration::seconds(3)),
            parent_pid: None,
            state,
            running: false,
            queued: Some(started - chrono::Duration::seconds(3)),
            started: Some(started),
            waited_seconds: Some(3.0),
            held_seconds: Some(held),
            status,
            verdict: None,
            wall_seconds: None,
            adjusted_seconds: None,
            abandoned: Vec::new(),
            remote_take: None,
            cold: None,
            critical_pid: None,
        }
    };
    let mut running = run(
        4100,
        r"C:\Users\me\.cargo\bin\cargo.exe nextest run -p rustling-tulip-native",
        "rustling-tulip",
        Some(0),
        GateRunState::Running,
        None,
        0,
        360.0,
    );
    running.running = true;
    running.held_seconds = None;
    let mut fell_back = run(
        3980,
        "cargo build --release",
        "rustling-tulip",
        Some(2),
        GateRunState::Ok,
        Some(0),
        41,
        203.0,
    );
    fell_back.fallback = Some("full".to_owned());
    let runs = vec![
        run(
            3990,
            "cargo nextest run --workspace",
            "rustling-tulip",
            Some(1),
            GateRunState::Ok,
            Some(0),
            4,
            108.0,
        ),
        run(
            3985,
            "dotnet test",
            "yaat",
            Some(0),
            GateRunState::Failed,
            Some(1),
            3,
            42.0,
        ),
        run(
            3982,
            "pwsh -NoProfile -File tools/check.ps1",
            "claude-config",
            None,
            GateRunState::Failed,
            Some(124),
            26,
            600.0,
        ),
        fell_back,
    ];
    let summary = |command: &str, repo: &str, count: u32, p90: f64| GateCommandSummary {
        command: command.to_owned(),
        repo: Some(repo.to_owned()),
        remote: false,
        count,
        p50_seconds: p90 * 0.7,
        p90_seconds: p90,
        max_seconds: p90 * 1.4,
    };
    DaemonMessage::GateHistory {
        request_id,
        runs,
        open: vec![running],
        summary: vec![
            summary("cargo nextest run --workspace", "rustling-tulip", 42, 118.0),
            summary("cargo clippy --workspace", "rustling-tulip", 31, 64.0),
            summary("dotnet test", "yaat", 18, 252.0),
            summary("cargo build --release", "rustling-tulip", 9, 3780.0),
            summary("pwsh tools/check.ps1", "claude-config", 6, 37.0),
            // The live gates' rows, past the four the week block shows.
            summary(
                r"C:\Users\me\.cargo\bin\cargo.exe nextest run -p rustling-tulip-native",
                "rustling-tulip",
                5,
                343.0,
            ),
            summary("cargo clippy --workspace -- -D warnings", "gate", 5, 257.0),
            summary("cargo fmt --all --check", "rustling-tulip", 5, 129.0),
            summary("cargo nextest run --workspace", "ops-tower", 5, 343.0),
            GateCommandSummary {
                remote: true,
                ..summary("dotnet test yaat.slnx", "yaat", 5, 429.0)
            },
        ],
    }
}

/// The fake daemon's gate state at `now`, after lane A's busy state: heavy
/// 4 with two busy slots, a held one and a free one with a stale claim, and
/// a gate waiting for it; light 2 with one busy; one queue ticket; a remote
/// pool of 2 with one busy.
#[expect(
    clippy::too_many_lines,
    reason = "one literal fixture, read top to bottom like the mock's state"
)]
fn shot_gate_state(now: DateTime<Utc>) -> protocol::GateState {
    use protocol::{
        GateClaim, GatePool, GateQueueTicket, GateRemotePool, GateSlot, GateSlotKind,
        GateSlotState, GateWaiting,
    };
    let slot = |index: u32, state: GateSlotState| GateSlot {
        index,
        name: format!("gate-slot-{index}"),
        state,
        claim: None,
        stale: None,
        processes: 0,
        last_line: None,
        critical: false,
        extra: Some(false),
    };
    let claim = |pid: u32, minutes: i64, cwd: &str, command: &str| GateClaim {
        pid: Some(pid),
        started: Some(now - chrono::Duration::minutes(minutes)),
        cwd: Some(cwd.to_owned()),
        command: Some(command.to_owned()),
        log: Some(format!(r"C:\Users\me\AppData\Local\gate\logs\{pid}.log")),
        timeout_seconds: Some(1800.0),
        command_key: None,
        repo: None,
    };
    // A busy slot's claim carries the key and repo of its summary row in
    // `shot_gate_history`, so its row shows the usual time.
    let busy = |index: u32,
                pid: u32,
                minutes: i64,
                cwd: &str,
                command: &str,
                line: &str,
                (repo, key): (&str, &str)| GateSlot {
        claim: Some(GateClaim {
            command_key: Some(key.to_owned()),
            repo: Some(repo.to_owned()),
            ..claim(pid, minutes, cwd, command)
        }),
        processes: 4,
        last_line: Some(line.to_owned()),
        ..slot(index, GateSlotState::Busy)
    };
    let waiting_since = now - chrono::Duration::minutes(1);
    let heavy = GatePool {
        kind: GateSlotKind::Heavy,
        count: 4,
        default: 4,
        set: Some(4),
        problem: None,
        slots: vec![
            busy(
                0,
                4100,
                6,
                r"X:\dev\rustling-tulip.wt\rt-1001",
                r"C:\Users\me\.cargo\bin\cargo.exe nextest run -p rustling-tulip-native",
                "PASS [ 0.071s] ui_gates::the_badge_counts_busy_and_held_slots",
                (
                    "rustling-tulip",
                    r"C:\Users\me\.cargo\bin\cargo.exe nextest run -p rustling-tulip-native",
                ),
            ),
            busy(
                1,
                4102,
                2,
                r"X:\dev\gate.wt\g-41",
                "cargo clippy --workspace -- -D warnings",
                "Checking gate-state v0.4.0",
                ("gate", "cargo clippy --workspace -- -D warnings"),
            ),
            slot(2, GateSlotState::Held),
            GateSlot {
                stale: Some(claim(3920, 40, r"X:\dev\repo", "cargo build")),
                ..slot(3, GateSlotState::Free)
            },
        ],
        waiting: vec![GateWaiting {
            pid: 4210,
            since: Some(waiting_since),
            cwd: Some(r"X:\dev\ops-tower".to_owned()),
            command_line: "cargo nextest run --workspace".to_owned(),
            command_key: Some("cargo nextest run --workspace".to_owned()),
            repo: Some("ops-tower".to_owned()),
        }],
    };
    let light = GatePool {
        kind: GateSlotKind::Light,
        count: 2,
        default: 2,
        set: None,
        problem: None,
        slots: vec![
            busy(
                0,
                4120,
                1,
                r"X:\dev\rustling-tulip",
                "cargo fmt --all --check",
                "Diff in apps/native/src/gates_view.rs",
                ("rustling-tulip", "cargo fmt --all --check"),
            ),
            slot(1, GateSlotState::Free),
        ],
        waiting: Vec::new(),
    };
    protocol::GateState {
        now: Some(now),
        machine: "LEFTOS-DESK".to_owned(),
        processors: 16,
        critical: None,
        queue: vec![GateQueueTicket {
            kind: "heavy".to_owned(),
            holds: false,
            remote: false,
            pool: None,
            pinned: false,
            pid: 4210,
            arrived: Some(waiting_since),
            age_seconds: 60.0,
            cwd: Some(r"X:\dev\ops-tower".to_owned()),
            command_line: Some("cargo nextest run --workspace".to_owned()),
            reason: None,
            expected: None,
            command_key: Some("cargo nextest run --workspace".to_owned()),
            repo: Some("ops-tower".to_owned()),
        }],
        pools: vec![heavy, light],
        remote: Some(GateRemotePool {
            count: 2,
            problem: None,
            slots: vec![
                busy(
                    0,
                    5100,
                    3,
                    r"X:\dev\yaat",
                    "dotnet test yaat.slnx",
                    "Passed!  - Failed: 0, Passed: 412",
                    ("yaat", "dotnet test yaat.slnx"),
                ),
                slot(1, GateSlotState::Free),
            ],
        }),
        builders: Vec::new(),
        covered: Vec::new(),
    }
}

/// Opens the Costs tab, as the Dashboard header's Today figure does.
fn open_costs(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| root.open_or_focus_costs(window, cx));
    Ok(())
}

/// The daemon's answer to the `costs` shot's `OpenCostsTab` `id`: the new
/// tab, then the open's reply naming it.
fn costs_opened(id: &str) -> Result<Vec<DaemonMessage>> {
    let tab = serde_json::from_value(json!({
        "id": COSTS_TAB,
        "name": "Costs",
        "content": { "kind": "costs" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .context("the Costs tab fixture")?;
    Ok(vec![
        DaemonMessage::TabUpdated { tab },
        DaemonMessage::CostsTabOpened {
            id: id.to_owned(),
            tab_id: COSTS_TAB.to_owned(),
        },
    ])
}

/// Opens the Plan tab, as the rail's Plan button does.
fn open_plan(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| root.open_or_focus_plan(window, cx));
    Ok(())
}

/// Opens the Plan tab with its Backlog column, as presses on the rail's Plan
/// button and the header's Backlog chip do.
fn open_plan_backlog(window: &mut Window, cx: &mut App) -> Result<()> {
    open_plan(window, cx)?;
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, RootView::toggle_plan_backlog);
    Ok(())
}

/// Opens the Plan tab with [`PLAN_DETAIL_ISSUE`]'s detail, as a press on the
/// rail's Plan button and on the issue's card do.
fn open_plan_detail(window: &mut Window, cx: &mut App) -> Result<()> {
    open_plan(window, cx)?;
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.toggle_plan_detail(PLAN_DETAIL_ISSUE, window, cx);
    });
    Ok(())
}

/// The Plan detail shots' answer to the `GetPlanIssue` `msg`: the Linear
/// context that links the description's identifiers, then the blocked issue
/// with a description, three comments and three sub-issues.
fn shot_plan_detail(msg: &ClientMessage, now: DateTime<Utc>) -> Result<Vec<DaemonMessage>> {
    const DESCRIPTION: &str = "The Plan tab draws the board the daemon already serves, so \
        nobody leaves the app to see what is next.\n\n\
        ## What it shows\n\n\
        - [x] The repo pills and **Active only**\n\
        - [x] Four columns, To do in project groups\n\
        - [ ] The live session on each card, as RT-139 marks it\n\n\
        ```rust\nlet columns = store.columns(filter, &live, &expanded);\n```\n\n\
        Cards open this pane; see RT-141 for its layout.\n";
    let ClientMessage::GetPlanIssue { request_id, .. } = msg else {
        bail!("not an issue request");
    };
    let mut issue = shot_plan_issues(now)
        .into_iter()
        .find(|issue| issue["identifier"] == PLAN_DETAIL_ISSUE)
        .context("the detail's issue")?;
    issue["project_id"] = json!("plan");
    issue["parent"] = json!("RT-56");
    issue["labels"] = json!(["native", "plan"]);
    issue["releases"] = json!(["vNext"]);
    issue["assignee"] = json!("Sam");
    issue["waits_on"]["note"] = json!("the read and the backlog land first");
    issue["waits_on"]["noted_at"] = json!(now - chrono::Duration::hours(5));
    let comment = |author: Option<&str>, hours: i64, body: &str| {
        json!({
            "author": author,
            "body": body,
            "created_at": now - chrono::Duration::hours(hours),
        })
    };
    let child = |id: &str, title: &str, column: &str| json!({ "identifier": id, "title": title, "column": column });
    let detail = parse_message(json!({
        "type": "plan_issue_detail",
        "request_id": request_id,
        "detail": {
            "issue": issue,
            "description": DESCRIPTION,
            "comments": [
                comment(None, 75, "Mapped the board's wire types onto the columns."),
                comment(Some("Robin"), 30, "Keep the cards to two lines, with `…` past that."),
                comment(Some("Sam"), 5, "Waiting: the read and the backlog land first, see RT-134."),
            ],
            "children": [
                child("RT-136", "Wire types for the board's columns and cards", "done"),
                child("RT-137", "Parse the waiting note into a card's reason", "doing"),
                child("RT-138", "Link Doing cards to their live session", "todo"),
            ],
            "fetched_at": now,
        },
    }))
    .context("the Plan issue detail")?;
    Ok(vec![phone_linear_context(), detail])
}

/// The `plan-backlog` shot's answer to the `GetPlanBacklog` `msg`: four
/// fresh issues of RT, two of YA from a copy 25 minutes old, none else.
fn shot_backlog(msg: &ClientMessage, now: DateTime<Utc>) -> Result<DaemonMessage> {
    let ClientMessage::GetPlanBacklog {
        team_key,
        request_id,
    } = msg
    else {
        bail!("not a backlog request");
    };
    let team = team_key.as_str();
    let issue = |id, priority, title| shot_plan_issue(id, "backlog", priority, title, json!({}));
    let issues = match team {
        "RT" => vec![
            issue("RT-150", 3, "Group the Done column by day"),
            issue("RT-151", 4, "Drag a card between the columns of the board"),
            issue("RT-152", 0, "Colour the cards by label"),
            issue("RT-153", 4, "Show an issue's estimate"),
        ],
        "YA" => vec![
            issue("YA-70", 2, "Read the winds aloft forecast"),
            issue("YA-71", 0, "Replay a recorded approach"),
        ],
        _ => Vec::new(),
    };
    let stale = team == "YA";
    let minutes = if stale { 25 } else { 1 };
    parse_message(json!({
        "type": "plan_backlog",
        "request_id": request_id,
        "team_key": team,
        "issues": issues,
        "fetched_at": now - chrono::Duration::minutes(minutes),
        "stale": stale,
    }))
    .context("the Plan backlog")
}

/// The daemon's answer to a Plan shot's `OpenPlanTab` `id`: the new tab,
/// then the open's reply naming it.
fn plan_opened(id: &str) -> Result<Vec<DaemonMessage>> {
    let tab = serde_json::from_value(json!({
        "id": PLAN_TAB,
        "name": "Plan",
        "content": { "kind": "plan" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .context("the Plan tab fixture")?;
    Ok(vec![
        DaemonMessage::TabUpdated { tab },
        DaemonMessage::PlanTabOpened {
            id: id.to_owned(),
            tab_id: PLAN_TAB.to_owned(),
        },
    ])
}

/// The board `view` draws at `now`: no key on the host, the last good copy
/// after a failed read, or a fresh one.
fn shot_plan(view: View, now: DateTime<Utc>) -> Result<DaemonMessage> {
    let mut board = if view == View::PlanEmpty {
        json!({ "problem": "no_key" })
    } else if matches!(view, View::DashboardRepo | View::DashboardRepoNarrow) {
        shot_lanes_board(now)
    } else {
        json!({
            "fetched_at": now - chrono::Duration::seconds(70),
            "repos": [
                { "repo_id": TULIP, "team_key": "RT", "source": "saved" },
                { "repo_id": YAAT, "team_key": "YA", "source": "inferred" },
                { "repo_id": DECK_SERVER, "team_key": "FD", "source": "inferred" },
            ],
            "projects": [{ "id": "plan", "name": "Plan tab", "url": "" }],
            "issues": shot_plan_issues(now),
        })
    };
    if view == View::PlanBacklog
        && let Some(repos) = board["repos"].as_array_mut()
    {
        repos.push(json!({ "repo_id": DECK_CLIENT, "source": "none" }));
    }
    if view.shows_plan_detail()
        && let Some(issues) = board["issues"].as_array_mut()
    {
        for issue in issues {
            if issue["identifier"] == PLAN_DETAIL_ISSUE {
                issue["session_ids"] = json!(["s-petal"]);
                issue["state"] =
                    json!({ "name": "Blocked", "kind": "started", "color": "#eb5757" });
            }
        }
    }
    if view == View::PlanError {
        board["fetched_at"] = json!(now - chrono::Duration::minutes(14));
        board["stale"] = json!(true);
        board["error"] = json!(
            "Linear answered HTTP 503: the service is temporarily unavailable, try again later"
        );
    }
    parse_message(json!({ "type": "plan_board", "board": board })).context("the Plan board")
}

/// The By repo shots' board: five To do issues for `tulip`, none for `yaat`
/// and no team for the deck server.
fn shot_lanes_board(now: DateTime<Utc>) -> Value {
    let mut issues = shot_plan_todo();
    issues.truncate(5);
    json!({
        "fetched_at": now - chrono::Duration::seconds(70),
        "repos": [
            { "repo_id": TULIP, "team_key": "RT", "source": "saved" },
            { "repo_id": YAAT, "team_key": "YA", "source": "inferred" },
            { "repo_id": DECK_SERVER, "source": "none" },
        ],
        "issues": issues,
    })
}

/// One issue of the Plan shots: `id` in `column`, its team the identifier's,
/// with `extra`'s fields over the common ones.
fn shot_plan_issue(id: &str, column: &str, priority: usize, title: &str, extra: Value) -> Value {
    let label = ["No priority", "Urgent", "High", "Medium", "Low"][priority];
    let mut issue = json!({
        "identifier": id,
        "title": title,
        "url": format!("https://linear.app/acme/issue/{id}"),
        "team_key": id.split('-').next(),
        "column": column,
        "priority": priority,
        "priority_label": label,
    });
    if let (Some(fields), Value::Object(extra)) = (issue.as_object_mut(), extra) {
        fields.extend(extra);
    }
    issue
}

/// The Plan shots' To do issues: two groups, the first over seven cards with
/// a sub-issue.
fn shot_plan_todo() -> Vec<Value> {
    let in_plan = || json!({ "project_id": "plan" });
    let sub_issue = json!({ "project_id": "plan", "parent": "RT-141" });
    let none = || json!({});
    let todo = |id, priority, title, extra| shot_plan_issue(id, "todo", priority, title, extra);
    vec![
        todo("RT-140", 1, "Keep the board when a read fails", in_plan()),
        todo("RT-141", 2, "Dock the issue detail on the right", in_plan()),
        todo(
            "RT-142",
            3,
            "Render the description's checklists and links in the detail pane",
            sub_issue,
        ),
        todo("RT-143", 2, "Start a session from a card", in_plan()),
        todo("RT-144", 3, "Pick a repo's team from the header", in_plan()),
        todo("RT-145", 4, "Backlog column", in_plan()),
        todo("RT-146", 0, "Filter by label", in_plan()),
        todo("RT-147", 4, "Remember expanded groups", in_plan()),
        todo("RT-148", 4, "Keyboard walk over the cards", in_plan()),
        todo("FD-21", 3, "Negotiate protocol v24", none()),
        todo("FD-22", 0, "Drop the v22 shims", none()),
    ]
}

/// The Plan shots' issues: To do's, then two in Doing (one with a working
/// and an asking session), three Blocked (by issues, with a note, with
/// neither) and four Done.
fn shot_plan_issues(now: DateTime<Utc>) -> Vec<Value> {
    let done = |id, priority, title, hours: i64| {
        let at = now - chrono::Duration::hours(hours);
        shot_plan_issue(id, "done", priority, title, json!({ "completed_at": at }))
    };
    let doing = |id, title, state, sessions: &[&str]| {
        let state = json!({ "name": state, "kind": "started", "color": "#f2c94c" });
        let extra = json!({ "state": state, "session_ids": sessions });
        shot_plan_issue(id, "doing", 2, title, extra)
    };
    let blockers = json!({ "waits_on": { "blockers": [
        { "identifier": "RT-131", "title": "Board read" },
        { "identifier": "RT-134", "title": "Backlog and detail" },
    ] } });
    let note = json!({ "waits_on": {
        "note": "the owner picks between the two drawer layouts before this can be drawn",
    } });
    let mut issues = shot_plan_todo();
    issues.extend([
        doing(
            "RT-139",
            "Polish the petal footer and bring the recover dialog's keys in line with it",
            "In Progress",
            &["s-petal", "s-recover"],
        ),
        doing("YA-57", "Parse METAR remarks", "In Review", &[]),
        shot_plan_issue("RT-135", "blocked", 2, "Draw the Plan board", blockers),
        shot_plan_issue("RT-128", "blocked", 3, "Dashboard drawer layout", note),
        shot_plan_issue("YA-60", "blocked", 0, "Import the sector file", json!({})),
        done("RT-131", 2, "Read the board from Linear", 2),
        done("RT-127", 3, "Infer a repo's team from its commits", 9),
        done("YA-55", 4, "Tidy the approach gate", 30),
        done("FD-19", 0, "Log the negotiated version", 80),
    ]);
    issues
}

/// The `costs` shot's share on the local day `back` days before today:
/// a weekly pattern, nothing before counting began 18 days ago.
fn shot_costs_spend(back: u64) -> f64 {
    const WEEK: [f64; 7] = [14.2, 9.8, 22.4, 17.1, 6.3, 0.0, 11.7];
    if back > 18 {
        return 0.0;
    }
    usize::try_from(back % 7).map_or(0.0, |day| WEEK[day])
}

/// The `costs` shot's dispatched runs' spend on the local day `back` days
/// before today: several days of the last two weeks.
fn shot_dispatch_spend(back: u64) -> f64 {
    match back {
        0 => 2.4,
        2 => 3.1,
        4 => 1.2,
        6 => 4.6,
        9 => 2.2,
        13 => 1.7,
        _ => 0.0,
    }
}

/// One `costs` shot session row.
fn shot_costs_session(
    label: &str,
    repo: Option<&str>,
    share_usd: f64,
) -> protocol::CostsSessionRow {
    protocol::CostsSessionRow {
        label: label.to_owned(),
        repo: repo.map(str::to_owned),
        share_usd,
        api_usd: share_usd * 4.3,
    }
}

/// The `costs` shot's By session lists: five sessions and Other sessions,
/// each range's figures a multiple of today's.
fn shot_costs_sessions() -> protocol::CostsSessionLists {
    let list = |scale: f64| {
        vec![
            shot_costs_session("RT-2340 Costs tab", Some("rustling-tulip"), 5.1 * scale),
            shot_costs_session("Fix the approach gate", Some("yaat"), 3.4 * scale),
            shot_costs_session("Tidy the hooks", Some("claude-config"), 2.2 * scale),
            shot_costs_session("RT-2311 phone inbox", Some("rustling-tulip"), 1.6 * scale),
            shot_costs_session("Release notes", Some("rustling-tulip"), 0.9 * scale),
            shot_costs_session("Other sessions", None, 1.0 * scale),
        ]
    };
    protocol::CostsSessionLists {
        today: list(1.0),
        week: list(6.1),
        month: list(15.3),
    }
}

/// The fake daemon's `Costs` reply to `request_id` at `now`: three
/// accounts at $200, 30 days of bars and rows with counting begun 18 days
/// ago (so All is partly counted), three repositories and the unmatched
/// row, and five sessions plus Other sessions per range.
fn shot_costs(now: DateTime<Utc>, request_id: Option<String>) -> DaemonMessage {
    use protocol::{
        CostsAccount, CostsBar, CostsDayRow, CostsFigures, CostsRepoRow, CostsReport, CostsTile,
        CostsTiles,
    };
    let today = now.with_timezone(&chrono::Local).date_naive();
    let per_day = 600.0 / 31.0;
    let sum = |days: u64| (0..days).map(shot_costs_spend).sum::<f64>();
    let spent = |days: u64| (0..days).map(shot_dispatch_spend).sum::<f64>();
    let tile = |days: u64, subscribed: bool, partly_counted: bool| CostsTile {
        share_usd: sum(days),
        api_usd: sum(days) * 4.3,
        dispatch_usd: spent(days),
        subscriptions_usd: subscribed
            .then(|| per_day * f64::from(u32::try_from(days).unwrap_or(0))),
        partly_counted,
    };
    let figures = |days: u64, part: f64, dispatch: f64| CostsFigures {
        share_usd: sum(days) * part,
        api_usd: sum(days) * part * 4.3,
        dispatch_usd: spent(days) * dispatch,
    };
    let repo = |label: &str, matched: bool, part: f64, dispatch: f64| CostsRepoRow {
        label: label.to_owned(),
        matched,
        today: figures(1, part, dispatch),
        week: figures(7, part, dispatch),
        month: figures(30, part, dispatch),
    };
    let report = CostsReport {
        tiles: CostsTiles {
            today: tile(1, true, false),
            week: tile(7, true, false),
            month: tile(30, true, true),
            all: tile(30, false, true),
        },
        subscriptions_per_day_usd: per_day,
        bars: (0..30_u64)
            .map(|back| CostsBar {
                day: today - chrono::Days::new(back),
                share_usd: shot_costs_spend(back),
                api_usd: shot_costs_spend(back) * 4.3,
                dispatch_usd: shot_dispatch_spend(back),
            })
            .rev()
            .collect(),
        by_repository: vec![
            repo("rustling-tulip", true, 0.55, 0.5),
            repo("yaat", true, 0.25, 0.3),
            repo("claude-config", true, 0.12, 0.2),
            repo("Not matched to a repository", false, 0.08, 0.0),
        ],
        by_day: (0..30_u64)
            .map(|back| CostsDayRow {
                day: today - chrono::Days::new(back),
                share_usd: shot_costs_spend(back),
                api_usd: shot_costs_spend(back) * 4.3,
                dispatch_usd: shot_dispatch_spend(back),
                sessions: if shot_costs_spend(back) > 0.0 {
                    3 + u32::try_from(back % 4).unwrap_or(0)
                } else {
                    0
                },
            })
            .collect(),
        by_session: shot_costs_sessions(),
        accounts: ["work", "personal", "lab"]
            .into_iter()
            .map(|key| CostsAccount {
                key: key.to_owned(),
                price_usd: 200.0,
                identity: String::new(),
            })
            .collect(),
        counted: Vec::new(),
        since: Some(now - chrono::Duration::days(18)),
        dispatch_label: Some("DeepSeek".to_owned()),
    };
    DaemonMessage::Costs {
        request_id,
        report: Some(report),
    }
}

/// Shows the Gates panel.
fn show_gates(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| root.show_gates(window, cx));
    Ok(())
}

/// Opens the CPU and RAM pills' menu, as a right-click on This PC's pill
/// does, but just above the footer so the shot shows the pills under it.
fn open_perf_menu(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    let at = gpui::point(
        px(PERF_MENU_X),
        window.viewport_size().height - px(FOOTER_HEIGHT + PERF_MENU_HEIGHT),
    );
    root.update(cx, |root, cx| root.open_perf_menu(at, cx));
    Ok(())
}

/// How far from the window's left edge the `perf` shot opens its menu.
const PERF_MENU_X: f32 = 420.0;
/// Room for the `perf` shot's menu above the footer: its header and three
/// machine rows.
const PERF_MENU_HEIGHT: f32 = 130.0;

/// Opens the Open a shell dialog on This PC with [`SHOT_SHELL_FOLDER`] in
/// its folder field, the caret at its end.
fn open_shell(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.open_shell_dialog_with_folder(SHOT_SHELL_FOLDER, window, cx);
    });
    Ok(())
}

/// Opens the accounts popover from the footer's chip.
fn open_accounts(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.toggle_accounts();
        cx.notify();
    });
    Ok(())
}

/// The fake daemon's default-shell choices, as a Windows host with
/// PowerShell 7 and Git Bash but no WSL lists them.
fn shot_shell_choices() -> DaemonMessage {
    let choice = |id: &str, label: &str, available: bool| protocol::ShellChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        available,
        path: None,
        hosts_agents: true,
    };
    DaemonMessage::ShellChoices {
        choices: vec![
            choice("auto", "Automatic", true),
            choice("pwsh", "PowerShell 7", true),
            choice("powershell", "Windows PowerShell", true),
            choice("cmd", "Command Prompt", true),
            choice("git-bash", "Git Bash", true),
            choice("wsl", "WSL", false),
            choice("custom", "Custom", true),
        ],
    }
}

/// One finished or running tool call of the `chat` shot.
fn chat_tool(
    id: &str,
    name: &str,
    kind: ToolKind,
    summary: &str,
    result: Option<&str>,
) -> ChatEntry {
    ChatEntry::Tool {
        id: id.to_owned(),
        name: name.to_owned(),
        summary: summary.to_owned(),
        input: format!("{{\"file_path\": \"{DIFF_PATH}\"}}"),
        result: result.map(|text| ToolOutcome {
            text: text.to_owned(),
            is_error: false,
        }),
        parent_id: None,
        tail_paths: Vec::new(),
        kind,
        script: None,
    }
}

/// Script call `id` of the `chat` shot carrying `facts`, its result failed
/// or not.
fn chat_script(id: &str, facts: ScriptFacts, failed: bool) -> ChatEntry {
    ChatEntry::Tool {
        id: id.to_owned(),
        name: "REPL".to_owned(),
        summary: facts.description.clone(),
        input: "{\"code\": \"await read(footer)\"}".to_owned(),
        result: Some(ToolOutcome {
            text: if failed { "error" } else { "ok" }.to_owned(),
            is_error: failed,
        }),
        parent_id: None,
        tail_paths: Vec::new(),
        kind: ToolKind::Script,
        script: Some(facts),
    }
}

/// Call `entry` as one the script `parent` ran.
fn ran_by(mut entry: ChatEntry, parent: &str) -> ChatEntry {
    if let ChatEntry::Tool { parent_id, .. } = &mut entry {
        *parent_id = Some(parent.to_owned());
    }
    entry
}

/// The `chat` shot's two Code Mode scripts: a done one that read two files
/// and ran a command, and a failed one with its error.
fn chat_scripts() -> Vec<ChatEntry> {
    let done = ScriptFacts {
        description: "Read the footer and its spec".to_owned(),
        eval: Some(12),
        ms: Some(3200),
        error: None,
    };
    let failed = ScriptFacts {
        description: "Sum the pill widths".to_owned(),
        eval: Some(13),
        ms: Some(900),
        error: Some("TypeError: undefined is not an object".to_owned()),
    };
    vec![
        chat_script("x1", done, false),
        ran_by(
            chat_tool("x1r1", "Read", ToolKind::Read, DIFF_PATH, Some("412 lines")),
            "x1",
        ),
        ran_by(
            chat_tool(
                "x1r2",
                "Read",
                ToolKind::Read,
                "footer_spec.rs",
                Some("88 lines"),
            ),
            "x1",
        ),
        ran_by(
            chat_tool(
                "x1b1",
                "Bash",
                ToolKind::Run,
                "git diff --stat",
                Some("1 file"),
            ),
            "x1",
        ),
        chat_script("x2", failed, true),
    ]
}

/// The `chat` shot's read, search and run calls, a thinking row between two
/// of them, which follow `chat_scripts` and Compact draws with them as one
/// line.
fn footer_run() -> Vec<ChatEntry> {
    vec![
        chat_tool(
            "t4",
            "Read",
            ToolKind::Read,
            "apps/native/tests/ui/ui_footer.rs",
            Some("214 lines"),
        ),
        ChatEntry::Thinking {
            id: "k2".to_owned(),
            secs: Some(4),
        },
        chat_tool(
            "t5",
            "Grep",
            ToolKind::Search,
            "fn pill_gap",
            Some("3 matches"),
        ),
        chat_tool(
            "t6",
            "Glob",
            ToolKind::Search,
            "**/footer*.rs",
            Some("2 files"),
        ),
        chat_tool(
            "t7",
            "Bash",
            ToolKind::Run,
            "git status --short",
            Some("M footer.rs"),
        ),
    ]
}

/// The `phone-session` shot's done Code Mode script, which ran two reads.
fn phone_script() -> ChatEntry {
    let facts = ScriptFacts {
        description: "Check the pill gap in the footer spec".to_owned(),
        eval: Some(7),
        ms: Some(1800),
        error: None,
    };
    chat_script("x1", facts, false)
}

/// The `phone-session` shot's conversation: a message, three read calls (too
/// few to fold on the phone), an answer with a little Markdown, a Bash call
/// and a done script that ran two reads (drawn as its one line), the agent
/// working on.
fn phone_chat_reply(session_id: &str, request_id: Option<String>) -> DaemonMessage {
    let tool = chat_tool;
    let answer = "The install step now **checks the hash** before it unpacks:\n\n\
                  - `verify()` reads the `.sha256` beside the download\n\
                  - a mismatch stops with the expected value";
    let entries = vec![
        ChatEntry::User {
            id: "u1".to_owned(),
            text: "Make the installer check its download before unpacking.".to_owned(),
            pending: false,
        },
        tool(
            "t1",
            "Read",
            ToolKind::Read,
            "apps/native/src/phone/install.rs",
            Some("188 lines"),
        ),
        tool(
            "t2",
            "Read",
            ToolKind::Read,
            "apps/native/src/phone/hash.rs",
            Some("41 lines"),
        ),
        tool(
            "t3",
            "Read",
            ToolKind::Read,
            "apps/native/README.md",
            Some("96 lines"),
        ),
        ChatEntry::Answer {
            id: "a1".to_owned(),
            text: answer.to_owned(),
            live: false,
        },
        tool(
            "t4",
            "Bash",
            ToolKind::Run,
            "cargo nextest run -p rustling-tulip-native",
            Some("Tests  42 passed (42)"),
        ),
        phone_script(),
        ran_by(
            tool(
                "x1r1",
                "Read",
                ToolKind::Read,
                "apps/native/src/footer.rs",
                Some("212 lines"),
            ),
            "x1",
        ),
        ran_by(
            tool(
                "x1r2",
                "Read",
                ToolKind::Read,
                "apps/native/tests/ui/ui_footer.rs",
                Some("214 lines"),
            ),
            "x1",
        ),
    ];
    DaemonMessage::Chat {
        session_id: session_id.to_owned(),
        entries,
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Working,
            prompt: None,
        },
        request_id,
        catching_up: false,
    }
}

/// The `chat` shot's conversation: a row of each kind, a tool card done and
/// one still running, a run of two Code Mode scripts (one done, one failed)
/// and read, search and run calls with a thinking row between two (one
/// Compact line, the scripts' lines under it), a message not yet in the
/// transcript, and a live answer, under `screen`.
fn chat_reply(session_id: &str, request_id: Option<String>, screen: ChatScreen) -> DaemonMessage {
    let tool = chat_tool;
    let answer = "The footer now keeps **8 px** between its \
                  {{pills|pills, the {{status chips|status, branch and model chips}} along \
                  its bottom edge}}, so it {{reads calmer|reads calmer at a glance}}:\n\n\
                  - `pill()` takes the gap from its caller\n\
                  - the colours come from `palette.rs`\n\n\
                  ```rust\nlet gap = px(8.0);\n```";
    let mut entries = vec![
        ChatEntry::System {
            id: "cleared:c1".to_owned(),
            text: "Conversation cleared".to_owned(),
        },
        ChatEntry::User {
            id: "u1".to_owned(),
            text: "Tighten the footer spacing and check the pill colours.".to_owned(),
            pending: false,
        },
        ChatEntry::Thinking {
            id: "k1".to_owned(),
            secs: Some(14),
        },
        tool("t1", "Read", ToolKind::Read, DIFF_PATH, Some("412 lines")),
        ChatEntry::Receipt {
            id: "r1".to_owned(),
            question: "Allow Edit on footer.rs?".to_owned(),
            answer: "Yes".to_owned(),
        },
        tool(
            "t2",
            "Edit",
            ToolKind::Other,
            "footer.rs: the pill gap 6 px to 8 px",
            Some("ok"),
        ),
        ChatEntry::Answer {
            id: "a1".to_owned(),
            text: answer.to_owned(),
            live: false,
        },
        ChatEntry::TurnEnd {
            id: "e1".to_owned(),
            duration_ms: Some(72_000),
        },
        ChatEntry::User {
            id: "u2".to_owned(),
            text: "Now run the footer specs.".to_owned(),
            pending: true,
        },
        ChatEntry::Tool {
            id: "t3".to_owned(),
            name: "Bash".to_owned(),
            summary: FOOTER_SPECS.to_owned(),
            input: format!("{:#}", serde_json::json!({ "command": FOOTER_SPECS })),
            result: None,
            parent_id: None,
            tail_paths: vec![FOOTER_LOG.to_owned()],
            kind: ToolKind::Run,
            script: None,
        },
    ];
    entries.extend(chat_scripts());
    entries.extend(footer_run());
    entries.push(ChatEntry::Answer {
        id: "live:m2".to_owned(),
        text: "Running the footer specs now.\nThe first two pass".to_owned(),
        live: true,
    });
    DaemonMessage::Chat {
        session_id: session_id.to_owned(),
        entries,
        hidden: 0,
        screen,
        request_id,
        catching_up: false,
    }
}

/// The `summary` shot's screen: a Permission dialog for the footer specs'
/// command, pinned over the lines.
fn permission_screen() -> ChatScreen {
    let options = [(1, "Yes"), (2, "Yes, and don't ask again"), (3, "No")]
        .into_iter()
        .map(|(number, label)| ChatOption {
            number,
            label: label.to_owned(),
            description: None,
            selected: false,
        })
        .collect();
    ChatScreen {
        composer: ComposerState::Dialog,
        prompt: Some(ChatPrompt {
            id: "perm-1".to_owned(),
            kind: ChatPromptKind::Permission,
            subject: "cargo nextest run footer".to_owned(),
            body: "Do you want to run this command?".to_owned(),
            options,
            questions: Vec::new(),
            can_amend: true,
            always_allow_tip: None,
            multi: false,
            cursor: Some(1),
            adjust: None,
            preview: None,
        }),
    }
}

/// The `chat` shot's screen: the second of two questions, its first
/// answered, its question wrapped, two of its options described, and its
/// "Type something" option with the card's empty box beside it.
fn question_screen() -> ChatScreen {
    let options = [
        (
            1,
            "Integer helpers",
            Some("add, sub and div: the bodies that changed most since the last release"),
        ),
        (
            2,
            "Float helpers",
            Some("Moved files only; their bodies are as they were"),
        ),
        (3, "Both", None),
        (4, "Type something", None),
    ]
    .into_iter()
    .map(|(number, label, description)| ChatOption {
        number,
        label: label.to_owned(),
        description: description.map(str::to_owned),
        selected: false,
    })
    .collect();
    let questions = [("Scope", true, false), ("Tests", false, true)]
        .into_iter()
        .map(|(label, answered, current)| ChatQuestionTab {
            label: label.to_owned(),
            answered,
            current,
        })
        .collect();
    ChatScreen {
        composer: ComposerState::Dialog,
        prompt: Some(ChatPrompt {
            id: "ask-1".to_owned(),
            kind: ChatPromptKind::Question,
            subject: "Which helpers should the new footer specs cover first, given that the release goes out \
                to the beta channel tomorrow morning?"
                .to_owned(),
            body: String::new(),
            options,
            questions,
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: Some(1),
            adjust: None,
            preview: None,
        }),
    }
}

/// The `chat-btw` shot's screen: an answered `/btw` side question as the
/// daemon reads the 2.1.330 screen, its question and answer as the card's
/// body and Close its one option.
fn btw_screen() -> ChatScreen {
    ChatScreen {
        composer: ComposerState::Overlay {
            name: "btw".to_owned(),
        },
        prompt: Some(ChatPrompt {
            id: BTW_PROMPT.to_owned(),
            kind: ChatPromptKind::Overlay,
            subject: "Side question".to_owned(),
            body: "what is 2+2? one word\n\nFour".to_owned(),
            options: vec![ChatOption {
                number: 1,
                label: "Close".to_owned(),
                description: None,
                selected: false,
            }],
            questions: Vec::new(),
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: None,
            adjust: None,
            preview: None,
        }),
    }
}

/// The `chat-model-picker` shot's screen: the 2.1.330 `/model` picker with
/// its five rows as the daemon reads them, the cursor on the current model,
/// Haiku, its last.
fn model_picker_screen() -> ChatScreen {
    let options = [
        (
            1,
            "Default (recommended)",
            "Sonnet 5.5 · Efficient for routine tasks",
        ),
        (2, "Sonnet", "Sonnet 5.5 · Efficient for routine tasks"),
        (
            3,
            "Fable",
            "Fable 5.2 · Most capable for your hardest and longest-running tasks",
        ),
        (4, "Opus", "Opus 5.5 · Best for everyday, complex tasks"),
        (
            5,
            "Haiku",
            "Current · Haiku 5.5 · Fastest for quick answers",
        ),
    ]
    .into_iter()
    .map(|(number, label, description)| ChatOption {
        number,
        label: label.to_owned(),
        description: Some(description.to_owned()),
        selected: number == 5,
    })
    .collect();
    ChatScreen {
        composer: ComposerState::Dialog,
        prompt: Some(ChatPrompt {
            id: MODEL_PICKER_PROMPT.to_owned(),
            kind: ChatPromptKind::ModelPicker,
            subject: "Select model".to_owned(),
            body: String::new(),
            options,
            questions: Vec::new(),
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: Some(5),
            adjust: Some("Medium effort (default)".to_owned()),
            preview: None,
        }),
    }
}

/// The `summary` shot's lines over [`chat_reply`]'s entries: the ask, the
/// edit (drawn open) and the answer with the specs it started.
fn summary_reply(session_id: &str, request_id: Option<String>) -> DaemonMessage {
    let line = |id: &str, from: &str, to: &str, text: &str| StretchLine {
        id: id.to_owned(),
        from_entry: from.to_owned(),
        to_entry: to.to_owned(),
        started_at: None,
        ended_at: None,
        text: text.to_owned(),
        source: SummarySource::Model,
    };
    DaemonMessage::Summary {
        session_id: session_id.to_owned(),
        lines: vec![
            line(
                "u1",
                "u1",
                "k1",
                "Asked to tighten the footer spacing and check the pill colours",
            ),
            line(
                SUMMARY_OPEN_LINE,
                "t1",
                "t2",
                "Read footer.rs and, once allowed, widened the pill gap from 6 px to 8 px",
            ),
            line(
                "a1",
                "a1",
                "live:m2",
                "Explained the new gap and started the footer specs",
            ),
        ],
        request_id,
    }
}

/// The `chat` shot's running work as of `now`: two subagents, the footer
/// specs' shell and a wakeup 4 minutes off.
fn chat_work(now: DateTime<Utc>, session_id: &str) -> DaemonMessage {
    let sleeper = |id: &str, description: &str| WorkSubagent {
        id: id.to_owned(),
        description: description.to_owned(),
        agent_type: Some("general-purpose".to_owned()),
        since: Some(now - chrono::Duration::minutes(2)),
        from_screen: false,
    };
    DaemonMessage::ChatWork {
        session_id: session_id.to_owned(),
        subagents: vec![sleeper("a1", "Sleeper A"), sleeper("a2", "Sleeper B")],
        shells: vec![WorkShell {
            id: "b1".to_owned(),
            description: "Run the footer specs".to_owned(),
            command: Some("cargo nextest run footer".to_owned()),
            since: Some(now - chrono::Duration::minutes(3)),
            from_screen: false,
        }],
        wakeup_at: Some(now + chrono::Duration::minutes(4)),
    }
}

/// The `chat` shot's model pill: the model its session's main agent answers
/// with.
fn chat_model(session_id: &str) -> DaemonMessage {
    DaemonMessage::ChatModel {
        session_id: session_id.to_owned(),
        model: Some("claude-opus-5-5".to_owned()),
        label: Some("Opus 5.5".to_owned()),
        effort: Some("high".to_owned()),
        switch_command: Some("/model".to_owned()),
    }
}

/// The stashes a repo reports, as of `now`.
fn stashes(now: DateTime<Utc>, repo_id: &str, worktree_path: Option<&str>) -> Value {
    let at = |hours: i64| (now - chrono::Duration::hours(hours)).to_rfc3339();
    json!({
        "type": "stashes",
        "repo_id": repo_id,
        "worktree_path": worktree_path,
        "stashes": [
            { "id": "stash@{0}", "subject": "On feat/petal-footer: try a darker pill border", "created_at": at(3) },
            { "id": "stash@{1}", "subject": "WIP on main: 73ee3ee feat: recover dialog keeps the chosen conversation", "created_at": at(50) },
        ],
    })
}

/// The commits a repo reports, as of `now`: one page, then nothing.
fn commits(now: DateTime<Utc>, repo_id: &str, offset: u32, worktree_path: Option<&str>) -> Value {
    let subjects = [
        (
            "3de017a",
            "docs: plan agent CLI self-update and client screenshots for agents",
        ),
        (
            "87a6270",
            "docs: record Petal build-time rulings for PT.5-PT.9",
        ),
        (
            "3ee329a",
            "docs: plan built-in claude-swap accounts and CLI self-update",
        ),
        (
            "e35c200",
            "docs: land marked features through a feature branch PR",
        ),
        (
            "73ee3ee",
            "feat: recover dialog keeps the chosen conversation",
        ),
    ];
    let commits: Vec<Value> = if offset == 0 {
        (1_i64..)
            .zip(subjects)
            .map(|(hours, (short, subject))| {
                json!({
                    "sha": format!("{short}{}", "0".repeat(33)),
                    "short_sha": short,
                    "author_name": "Leftos Aslanoglou",
                    "author_email": "dev@example.com",
                    "authored_at": (now - chrono::Duration::hours(hours * 5)).to_rfc3339(),
                    "subject": subject,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    json!({
        "type": "commits",
        "repo_id": repo_id,
        "commits": commits,
        "offset": offset,
        "worktree_path": worktree_path,
    })
}

fn change(path: &str, status: &str) -> Value {
    json!({ "path": path, "status": status, "from_path": null })
}

/// Two staged and three unstaged files, for any repo and tree.
fn repo_status(repo_id: &str, worktree_path: Option<&str>) -> Value {
    json!({
        "type": "repo_status",
        "repo_id": repo_id,
        "worktree_path": worktree_path,
        "index_changes": [
            change("apps/native/src/footer.rs", "M"),
            change("apps/native/assets/icons/petal.svg", "A"),
        ],
        "worktree_changes": [
            change("apps/native/src/palette.rs", "M"),
            change("apps/native/src/sidebar_view.rs", "M"),
            change("docs/native-client.md", "M"),
        ],
    })
}

fn branches(repo_id: &str) -> Value {
    json!({
        "type": "branches",
        "repo_id": repo_id,
        "branches": ["main", PETAL_BRANCH, "feat/recover-keys", "feat/proto-v24"],
        "current": "main",
        "remote_branches": ["origin/main", "origin/feat/petal-footer"],
    })
}

/// The snapshot a `GetFileSnapshot` asks for: the footer before and after
/// the Petal session's edits, whatever path it names.
fn file_snapshot(msg: &ClientMessage) -> Result<DaemonMessage> {
    let ClientMessage::GetFileSnapshot {
        id,
        repo_id,
        path,
        against,
        worktree_path,
    } = msg
    else {
        bail!("not a file snapshot request");
    };
    Ok(DaemonMessage::FileSnapshot {
        id: id.clone(),
        repo_id: repo_id.clone(),
        path: path.clone(),
        against: against.clone(),
        old: FOOTER_OLD.to_owned(),
        new: footer_new()?,
        language: "rust".to_owned(),
        unavailable: None,
        worktree_path: worktree_path.clone(),
    })
}

/// The daemon's answer to a viewer shot's `OpenViewerTab` `id` of `path`:
/// the new tab, then the open's reply naming it.
fn viewer_opened(id: &str, path: &str) -> Result<Vec<DaemonMessage>> {
    let name = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .with_context(|| format!("the viewer path {path} has no file name"))?;
    let tab = serde_json::from_value(json!({
        "id": VIEWER_TAB,
        "name": name,
        "content": { "kind": "viewer", "path": path },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .context("the viewer tab fixture")?;
    Ok(vec![
        DaemonMessage::TabUpdated { tab },
        DaemonMessage::ViewerTabOpened {
            id: id.to_owned(),
            tab_id: VIEWER_TAB.to_owned(),
        },
    ])
}

/// The daemon's answer to the `dashboard` shot's `OpenDashboardTab` `id`:
/// the new tab, then the open's reply naming it.
fn dashboard_opened(id: &str) -> Result<Vec<DaemonMessage>> {
    let tab = serde_json::from_value(json!({
        "id": DASHBOARD_TAB,
        "name": "Dashboard",
        "content": { "kind": "dashboard" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .context("the Dashboard tab fixture")?;
    Ok(vec![
        DaemonMessage::TabUpdated { tab },
        DaemonMessage::DashboardTabOpened {
            id: id.to_owned(),
            tab_id: DASHBOARD_TAB.to_owned(),
        },
    ])
}

/// The session whose drawer the `dashboard` shot opens: the asking one,
/// which names [`SHOT_ISSUE`].
const DRAWER_SESSION: &str = "s-ask";

/// The `dashboard` shot's drawer detail for `session_id`, answering
/// `request_id` as of `now`: two summary lines, the prompt, a commit, a
/// changed file and an open pull request, and the session's start and
/// worktree.
fn shot_session_detail(
    session_id: &str,
    request_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<DaemonMessage> {
    let ago = |minutes: i64| now - chrono::Duration::minutes(minutes);
    parse_message(json!({
        "type": "session_detail",
        "session_id": session_id,
        "lines": [
            { "text": "Asked whether to merge the parser PR", "at": ago(3), "source": "model" },
            { "text": "Parsed the route and altitude blocks", "at": ago(12), "source": "model" },
        ],
        "prompt": "/nextup RT-139",
        "work": {
            "commits": [{
                "sha": "4f9c2e1a7b3d", "short_sha": "4f9c2e1",
                "subject": "feat: parse the flight plan's route block", "at": ago(14),
            }],
            "issues_done": [],
            "files": [{ "path": "src/FlightPlan/Parser.cs", "status": "M", "added": 42, "deleted": 7 }],
            "files_total": 1,
            "pull_request": { "number": 118, "state": "open", "checks": "passed" },
        },
        "started_at": ago(38),
        "worktrees": [YAAT_PATH],
        "request_id": request_id,
    }))
    .context("the drawer's detail")
}

/// The `dashboard` shot's sessions: the asking one holds a question, and
/// an exited run joins the unseen review in Done.
fn dashboard_rows(rows: &mut Vec<Row>) {
    for row in rows.iter_mut().filter(|row| row.id == "s-recover") {
        row.extra["pending_input"] = json!({
            "kind": "question",
            "questions": [{
                "question": "Bind Ctrl+R to Recover, or keep it free for the terminal?",
                "header": "Keys",
                "options": ["Bind Ctrl+R to Recover", "Keep it free"],
                "multi_select": false,
            }],
        });
    }
    for row in rows.iter_mut().filter(|row| row.id == "s-ask") {
        // Its title names an issue of This PC's team, drawn as a chip.
        row.label = "RT-139 Flight plan parser";
        row.extra["pending_input"] = json!({
            "kind": "permission",
            "tool_name": "Bash",
            "summary": "gh pr merge 118 --squash --delete-branch",
        });
    }
    rows.push(Row {
        id: "s-costs",
        label: "Costs per repository",
        status: "stopped",
        members: json!([member(YAAT, "feat/costs-per-repo", YAAT_PATH)]),
        minutes: 25,
        extra: json!({ "exit_code": 0 }),
    });
}

/// The `dashboard-compact` shot's other agents, about twenty in all across
/// the repos and the workspace; `dashboard_facts` gives three of them chips.
fn compact_rows(rows: &mut Vec<Row>) {
    let more = [
        (
            "s-c1",
            "Fold the Done group",
            "working",
            DECK_SERVER,
            DECK_SERVER_PATH,
        ),
        (
            "s-c2",
            "Measure the height probe",
            "idle",
            DECK_SERVER,
            DECK_SERVER_PATH,
        ),
        ("s-c3", "Port the replay parser", "working", YAAT, YAAT_PATH),
        (
            "s-c4",
            "Trim the arrival loader",
            "working",
            YAAT,
            YAAT_PATH,
        ),
        (
            "s-c5",
            "Rewrite the scenario docs",
            "working",
            DECK_CLIENT,
            DECK_CLIENT_PATH,
        ),
        (
            "s-c6",
            "Card text pass",
            "idle",
            DECK_CLIENT,
            DECK_CLIENT_PATH,
        ),
        ("s-c7", "Spike the hold pattern UI", "idle", YAAT, YAAT_PATH),
        ("s-c8", "Sort the strip bay", "idle", YAAT, YAAT_PATH),
        (
            "s-c9",
            "Add runway crossing checks",
            "idle",
            YAAT,
            YAAT_PATH,
        ),
        ("s-c10", "Daemon spawn verbs", "working", TULIP, TULIP_PATH),
    ];
    let mut minutes = 3;
    for (id, label, status, repo, path) in more {
        rows.push(Row {
            id,
            label,
            status,
            members: json!([member(repo, "feat/compact-fleet", path)]),
            minutes,
            extra: json!({}),
        });
        minutes += 4;
    }
}

/// The tracks the `dashboard` shot's watch is sent, as of `now`: a working
/// session in a gate after a restart gap, one that asks, and one idle; the
/// `dashboard-repo` shot's also holds the working session's dispatch run.
fn dashboard_tracks(now: DateTime<Utc>, view: View) -> Result<DaemonMessage> {
    let ago = |minutes: i64| now - chrono::Duration::minutes(minutes);
    let stretch = |session: &str, activity: &str, from: i64, to: Option<i64>| {
        json!({
            "repo": "tulip", "key": format!("session-{session}"), "kind": "session",
            "label": session, "activity": activity, "from": ago(from), "to": to.map(ago),
        })
    };
    let mark = |session: &str, kind: &str, from: i64, to: Option<i64>| {
        json!({
            "repo": "tulip", "key": format!("session-{session}"), "kind": kind,
            "label": session, "from": ago(from), "to": to.map(ago),
        })
    };
    let mut message = parse_message(json!({
        "type": "activity_tracks",
        "now": now,
        "hours": 2,
        "segments": [
            mark("s-petal", "gap", 120, Some(85)),
            stretch("s-petal", "idle", 85, Some(70)),
            stretch("s-petal", "working", 70, Some(40)),
            stretch("s-petal", "asking", 40, Some(30)),
            stretch("s-petal", "working", 30, None),
            mark("s-petal", "hold", 52, Some(47)),
            mark("s-petal", "hold", 4, None),
            stretch("s-ask", "working", 100, Some(12)),
            stretch("s-ask", "asking", 12, None),
            stretch("s-recover", "idle", 120, None),
            stretch("s-metar", "idle", 120, Some(60)),
            stretch("s-metar", "working", 60, Some(15)),
            stretch("s-metar", "idle", 15, None),
        ],
    }))?;
    if matches!(view, View::DashboardRepo | View::DashboardRepoNarrow)
        && let DaemonMessage::ActivityTracks { segments, .. } = &mut message
    {
        segments.push(parse_segment(json!({
            "repo": "tulip", "key": "dispatch-d1", "kind": "dispatch", "label": "d1",
            "activity": "working", "from": ago(9), "to": null,
        }))?);
    }
    Ok(message)
}

/// One wire segment of an activity track.
fn parse_segment(value: serde_json::Value) -> Result<protocol::ActivitySegment> {
    serde_json::from_value(value).context("the shot's activity segment")
}

/// The facts the `dashboard` shot's watch is sent, as of `now`: the
/// working session runs a subagent with a finished child, a shell and a
/// dispatch run, and its context reads hot.
fn dashboard_facts(now: DateTime<Utc>) -> Result<DaemonMessage> {
    let ago = |minutes: i64| now - chrono::Duration::minutes(minutes);
    let message = json!({
        "type": "dashboard_facts",
        "facts": [
            {
                "session_id": "s-petal",
                "now": { "kind": "running_tool", "text": "Running Bash · 1m: cargo nextest run -p native" },
                "agents": [
                    {
                        "key": "subagent:a1", "kind": "subagent", "name": "RT-139 Check the footer pill spacing",
                        "task": "Running Grep · footer.rs", "state": "running", "started_at": ago(4),
                        "model": "Opus 5.5", "effort": "high",
                        "children": [{
                            "key": "subagent:a2", "kind": "subagent", "name": "Read the palette",
                            "task": "finished · 3 tokens to reuse", "state": "finished", "started_at": ago(3),
                        }],
                    },
                    {
                        "key": "bg:b1", "kind": "shell", "name": "bg shell b1",
                        "task": "Running cargo watch -x check", "state": "running", "started_at": ago(12),
                    },
                    {
                        "key": "dispatch:d1", "kind": "dispatch", "name": "dispatch · RT-455 part B",
                        "task": "Writing the UI specs", "state": "running", "started_at": ago(9),
                        "stuck": { "kind": "tool_failures", "count": 3 },
                    },
                ],
                "context_percent": 86,
                "tokens_in": 3_100_000,
                "cost_usd": 2.46,
                "activity": [2, 4, 6, 3, 8, 12, 9, 5, 7, 10],
                "stuck": [{ "kind": "context_high" }],
                "last_activity_at": ago(0),
                "issue": "RT-455",
            },
            {
                "session_id": "s-recover",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 41,
                "tokens_in": 842_000,
                "cost_usd": 0.46,
                "activity": [3, 2, 1, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(6),
                "issue": "RT-444",
            },
            {
                "session_id": "s-ask",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 32,
                "tokens_in": 410_000,
                "cost_usd": 0.21,
                "activity": [2, 3, 1, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(3), "issue": SHOT_ISSUE,
            },
            {
                "session_id": "s-metar",
                "now": { "kind": "waiting_on_background", "text": "Waiting on a background task" },
                "agents": [{
                    "key": "bg:m1", "kind": "monitor", "name": "bg monitor m1",
                    "task": "Watching the METAR feed", "state": "running", "started_at": ago(25),
                }],
                "context_percent": 23,
                "tokens_in": 210_000,
                "cost_usd": 0.12,
                "activity": [0, 0, 1, 0, 0, 0, 0, 1, 0, 0],
                "last_activity_at": ago(25),
            },
            {
                "session_id": "s-review",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 64,
                "tokens_in": 1_400_000,
                "cost_usd": 1.08,
                "activity": [5, 6, 2, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(1),
            },
            {
                "session_id": "s-proto",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 18,
                "tokens_in": 96_000,
                "cost_usd": 0.004,
                "activity": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(48),
            },
            {
                "session_id": "s-costs",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 51,
                "tokens_in": 960_000,
                "cost_usd": 4.1,
                "activity": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(25),
                "issue": "OPS-340",
            },
        ],
        "totals": {},
        "linear_synced_at": null,
    });
    parse_message(with_compact_facts(message, now)).context("the Dashboard facts")
}

/// The facts the phone shots' watch is sent besides the Dashboard's: the
/// page's session reads 91% of its context, hot.
fn phone_session_facts() -> Result<DaemonMessage> {
    parse_message(json!({
        "type": "dashboard_facts",
        "facts": [{
            "session_id": PHONE_SHEET_SESSION,
            "now": { "kind": "unknown", "text": "" },
            "context_percent": 91,
        }],
        "totals": {},
        "linear_synced_at": null,
    }))
    .context("the phone session's facts")
}

/// `message` with `compact_facts` added to its facts.
fn with_compact_facts(mut message: Value, now: DateTime<Utc>) -> Value {
    if let Some(facts) = message["facts"].as_array_mut() {
        facts.extend(compact_facts(now));
    }
    message
}

/// The facts of the `dashboard-compact` shot's own agents: one runs five
/// nodes (a finished and a failed one among them), one three, and an idle
/// one keeps a dev server running.
fn compact_facts(now: DateTime<Utc>) -> [Value; 3] {
    let ago = |minutes: i64| now - chrono::Duration::minutes(minutes);
    [
        json!({
            "session_id": "s-c1",
            "now": { "kind": "running_tool", "text": "Running Bash · ssh mac-1" },
            "agents": [
                { "key": "subagent:c1", "kind": "subagent", "name": "Explore", "task": "reading the routes", "state": "running", "started_at": ago(6) },
                { "key": "subagent:c2", "kind": "subagent", "name": "code-review", "task": "3 findings", "state": "finished", "started_at": ago(5) },
                { "key": "bg:c3", "kind": "shell", "name": "gate: clippy", "task": "2 warnings", "state": "failed", "started_at": ago(4) },
                { "key": "gate:c4", "kind": "gate", "name": "gate: probe", "task": "40s", "state": "running", "started_at": ago(2) },
                { "key": "dispatch:c5", "kind": "dispatch", "name": "deepseek: gate-88", "task": "fix round 2", "state": "running", "started_at": ago(1) },
            ],
            "issue": "DLV-52",
        }),
        json!({
            "session_id": "s-c3",
            "now": { "kind": "running_tool", "text": "Running Bash · dotnet build" },
            "agents": [
                { "key": "subagent:c6", "kind": "subagent", "name": "implementer", "task": "porting the frame reader", "state": "running", "started_at": ago(8) },
                { "key": "subagent:c7", "kind": "subagent", "name": "Explore", "task": "read the old parser", "state": "finished", "started_at": ago(7) },
                { "key": "bg:c8", "kind": "shell", "name": "gate: dotnet build", "task": "1m", "state": "running", "started_at": ago(1) },
            ],
            "issue": "YAAT-590",
        }),
        json!({
            "session_id": "s-c7",
            "now": { "kind": "unknown", "text": "" },
            "agents": [
                { "key": "bg:c9", "kind": "shell", "name": "npm dev", "task": ":5174", "state": "running", "started_at": ago(39) },
            ],
        }),
    ]
}

/// The screen a session's scrollback replays.
fn screen_for(session_id: &str) -> String {
    let lines = match session_id {
        "s-shell" | PHONE_TERMINAL_SESSION => SHELL_SCREEN,
        "s-review" => CLAUDE_REVIEW_SCREEN,
        "s-petal" => CLAUDE_WORKING_SCREEN,
        _ => CLAUDE_IDLE_SCREEN,
    };
    lines.join("\r\n")
}

const CLAUDE_WORKING_SCREEN: &[&str] = &[
    "\x1b[90m>\x1b[0m Tighten the footer pill spacing and use the petal palette",
    "",
    "\x1b[32m●\x1b[0m \x1b[1mRead\x1b[0m(apps/native/src/footer.rs)",
    "  \x1b[90m⎿  Read 212 lines\x1b[0m",
    "",
    "\x1b[32m●\x1b[0m \x1b[1mUpdate\x1b[0m(apps/native/src/footer.rs)",
    "  \x1b[90m⎿  Updated footer.rs with 6 additions and 3 removals\x1b[0m",
    "",
    "\x1b[37m●\x1b[0m The pill now sits PILL_GAP (6 px) from the status text",
    "  and takes the petal accent. Running the sidebar specs next.",
    "",
    "\x1b[32m●\x1b[0m \x1b[1mBash\x1b[0m(cargo test -p rustling-tulip-native --test ui_sidebar)",
    "  \x1b[90m⎿  Running…\x1b[0m",
    "",
    "\x1b[38;5;209m✻ Brewing…\x1b[0m \x1b[90m(38s · ↑ 2.1k tokens · esc to interrupt)\x1b[0m",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "> ",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "  \x1b[38;5;177m⏵⏵ accept edits on\x1b[0m \x1b[90m(shift+tab to cycle)\x1b[0m\x1b[?25l",
];

const CLAUDE_IDLE_SCREEN: &[&str] = &[
    "\x1b[90m>\x1b[0m Summarize what changed since the last release",
    "",
    "\x1b[37m●\x1b[0m Three changes landed since v0.9.2: the recover dialog",
    "  keeps the chosen conversation, the METAR parser accepts RMK groups,",
    "  and the strip layout keeps its column widths across restarts.",
    "",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "> ",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "  \x1b[90m? for shortcuts\x1b[0m\x1b[?25l",
];

const CLAUDE_REVIEW_SCREEN: &[&str] = &[
    "\x1b[90m>\x1b[0m Review diff_model.rs for the hunk-merge edge cases",
    "",
    "\x1b[37m●\x1b[0m Two hunks one context line apart merge into one; the tests",
    "  cover a gap of three but not of one. Added that case.",
    "",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "> ",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "  \x1b[90m? for shortcuts\x1b[0m\x1b[?25l",
];

const SHELL_SCREEN: &[&str] = &[
    "\x1b[32mPS\x1b[0m D:\\src\\rustling-tulip> git log --oneline -3",
    "\x1b[33m3de017a\x1b[0m (\x1b[36mHEAD -> main\x1b[0m, \x1b[31morigin/main\x1b[0m) docs: plan agent CLI self-update",
    "\x1b[33m87a6270\x1b[0m docs: record Petal build-time rulings for PT.5-PT.9",
    "\x1b[33m3ee329a\x1b[0m docs: plan built-in claude-swap accounts and CLI self-update",
    "\x1b[32mPS\x1b[0m D:\\src\\rustling-tulip> cargo test -p protocol hello_decodes",
    "\x1b[1;32m    Finished\x1b[0m `test` profile [unoptimized + debuginfo] target(s) in 0.41s",
    "running 2 tests",
    "test tests::hello_decodes_with_scalar_only ... \x1b[32mok\x1b[0m",
    "test tests::hello_decodes_with_range_field ... \x1b[32mok\x1b[0m",
    "",
    "test result: \x1b[32mok\x1b[0m. 2 passed; 0 failed; 0 ignored; 0 measured; 119 filtered out",
    "",
    "\x1b[32mPS\x1b[0m D:\\src\\rustling-tulip> ",
];

/// The footer before the Petal session's edits.
/// The Markdown file the `viewer-md` shot renders: one block of each kind.
const README_MD: &str = "# Rustling Tulip

A native client for many parallel **Claude** sessions, with *worktrees*, \
`git` status and ~~no~~ a [Markdown viewer](https://example.com).

## Getting started

1. Install the prerequisites with `.\\rt.ps1 setup`.
2. Build and run the client:
   - `.\\rt.ps1 build`
   - `.\\rt.ps1 native`
3. Open a `.md` file from a terminal link.

- [x] Headings, lists and quotes
- [ ] Link clicks

> The daemon owns every PTY; the client is just a client.

```rust
fn main() -> anyhow::Result<()> {
    let count = 3; // sessions
    println!(\"{count} sessions\");
    Ok(())
}
```

| Tier | Runs | Needs |
|:-----|:----:|------:|
| UI specs | in process | nothing |
| Live e2e | real daemon | node |

---

![the main window](docs/main.png)
";

const FOOTER_OLD: &str = r"//! The footer: the connection pill, the status text and the log flyout.

use gpui::{Div, SharedString, div, prelude::*, px};

use crate::palette::{BAR_BG, BORDER, MUTED, TEXT};

/// The pill's height in logical pixels.
const PILL_HEIGHT: f32 = 16.0;
/// Space between the pill and the status text.
const PILL_GAP: f32 = 4.0;

/// What the footer shows.
pub struct Footer {
    pub label: SharedString,
    pub status: SharedString,
    pub connected: bool,
}

impl Footer {
    /// The pill: the connection label in a rounded border.
    fn pill(&self) -> Div {
        let color = if self.connected { TEXT } else { MUTED };
        div()
            .flex()
            .items_center()
            .h(px(PILL_HEIGHT))
            .px(px(6.0))
            .rounded_full()
            .border_1()
            .border_color(gpui::rgb(BORDER))
            .text_color(gpui::rgb(color))
            .child(self.label.clone())
    }

    /// The whole footer row.
    pub fn render(&self) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(PILL_GAP))
            .px(px(8.0))
            .bg(gpui::rgb(BAR_BG))
            .child(self.pill())
            .child(div().text_color(gpui::rgb(MUTED)).child(self.status.clone()))
    }
}
";

/// The Petal session's edits to [`FOOTER_OLD`], each `(from, to)`.
const FOOTER_EDITS: &[(&str, &str)] = &[
    ("BORDER, MUTED, TEXT};", "BORDER, MUTED, PETAL, TEXT};"),
    (
        "const PILL_GAP: f32 = 4.0;\n",
        "const PILL_GAP: f32 = 6.0;\n/// The status dot left of the pill's label.\nconst DOT_SIZE: f32 = 6.0;\n",
    ),
    (
        "    /// The pill: the connection label in a rounded border.\n",
        "    /// The pill: a status dot and the connection label in a rounded border.\n",
    ),
    ("{ TEXT } else { MUTED };", "{ PETAL } else { MUTED };"),
    (
        "            .text_color(gpui::rgb(color))\n            .child(self.label.clone())",
        "            .gap(px(4.0))\n            .text_color(gpui::rgb(TEXT))\n            .child(div().size(px(DOT_SIZE)).rounded_full().bg(gpui::rgb(color)))\n            .child(self.label.clone())",
    ),
    (
        "            .px(px(8.0))\n            .bg(gpui::rgb(BAR_BG))",
        "            .px(px(10.0))\n            .border_t_1()\n            .border_color(gpui::rgb(BORDER))\n            .bg(gpui::rgb(BAR_BG))",
    ),
];

/// The footer after the Petal session's edits.
fn footer_new() -> Result<String> {
    FOOTER_EDITS
        .iter()
        .try_fold(FOOTER_OLD.to_owned(), |text, (from, to)| {
            if text.contains(from) {
                Ok(text.replacen(from, to, 1))
            } else {
                Err(anyhow!("the footer fixture has no {from:?} to edit"))
            }
        })
}

/// Clicking the cloaked window, reading its pixels and writing them as a PNG.
#[cfg(windows)]
mod win32 {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, Result, anyhow, bail};
    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, ClientToScreen, CreateCompatibleBitmap,
        CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
        SelectObject,
    };
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetForegroundWindow, PW_RENDERFULLCONTENT, PostMessageW, WM_LBUTTONDOWN,
        WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    };

    /// How long the window gets to stop changing between captures.
    const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);
    /// The gap between two captures that must match.
    const CAPTURE_GAP: Duration = Duration::from_millis(250);
    /// `wParam` of a mouse message while the left button is down.
    const MK_LBUTTON: usize = 0x0001;
    /// Where the pointer is parked after a click: off the client area, so no
    /// hover or tooltip shows in the capture.
    const PARKED: (i32, i32) = (-10, -10);

    fn hwnd(address: usize) -> HWND {
        HWND(std::ptr::with_exposed_provenance_mut(address))
    }

    /// Clicks client point `at`, in logical pixels, of the window at
    /// `address` with posted mouse messages (a move, a press, a release), as
    /// the OS delivers a click, then parks the pointer off the client area.
    /// Posted messages reach only this window: the user's pointer and focus
    /// are untouched.
    pub fn click(address: usize, (x, y): (i32, i32)) -> Result<()> {
        let hwnd = hwnd(address);
        // SAFETY: a plain query on this live window; 0 means it has no DPI.
        let dpi = match unsafe { GetDpiForWindow(hwnd) } {
            0 => 96,
            dpi => i32::try_from(dpi).unwrap_or(96),
        };
        let at = coordinates(x * dpi / 96, y * dpi / 96);
        post(hwnd, WM_MOUSEMOVE, 0, at)?;
        post(hwnd, WM_LBUTTONDOWN, MK_LBUTTON, at)?;
        post(hwnd, WM_LBUTTONUP, 0, at)?;
        post(hwnd, WM_MOUSEMOVE, 0, coordinates(PARKED.0, PARKED.1))
    }

    /// Turns the wheel `notches` notches toward the user over client point
    /// `at`, in logical pixels, of the window at `address`, with one posted
    /// wheel message, whose position Windows gives in screen pixels.
    pub fn wheel_down(address: usize, (x, y): (i32, i32), notches: i16) -> Result<()> {
        /// One notch of the wheel, as `WM_MOUSEWHEEL` counts it.
        const WHEEL_DELTA: i16 = 120;
        let hwnd = hwnd(address);
        // SAFETY: a plain query on this live window; 0 means it has no DPI.
        let dpi = match unsafe { GetDpiForWindow(hwnd) } {
            0 => 96,
            dpi => i32::try_from(dpi).unwrap_or(96),
        };
        let mut at = POINT {
            x: x * dpi / 96,
            y: y * dpi / 96,
        };
        // SAFETY: `at` is a live POINT and `hwnd` a live window.
        if !unsafe { ClientToScreen(hwnd, &raw mut at) }.as_bool() {
            bail!("mapping the wheel's point to the screen failed");
        }
        let delta = notches.saturating_mul(-WHEEL_DELTA);
        let wparam = usize::from(delta.cast_unsigned()) << 16;
        post(hwnd, WM_MOUSEWHEEL, wparam, coordinates(at.x, at.y))
    }

    /// Client pixel (`x`, `y`) packed as a mouse message's `lParam`: two
    /// signed 16-bit words, `y` high.
    fn coordinates(x: i32, y: i32) -> isize {
        let packed = ((y & 0xffff) << 16) | (x & 0xffff);
        isize::try_from(packed).unwrap_or_default()
    }

    fn post(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> Result<()> {
        // SAFETY: posts a plain input message to a live window.
        unsafe { PostMessageW(Some(hwnd), message, WPARAM(wparam), LPARAM(lparam)) }
            .with_context(|| format!("posting mouse message {message:#x} to the window"))
    }

    /// The address of `window`'s Win32 handle, which crosses threads where
    /// an `HWND` cannot.
    pub fn window_address(window: &Window) -> Result<usize> {
        // `Window::window_handle` is gpui's own handle; the raw one is the trait's.
        match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => Ok(handle.hwnd.get().cast_unsigned()),
            other => Err(anyhow!("the window has no Win32 handle ({other:?})")),
        }
    }

    /// A capture of the client area: top-down rows of BGRA pixels.
    #[derive(PartialEq, Eq)]
    struct Frame {
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    }

    /// Captures the window at `address` until two captures in a row match or
    /// [`SETTLE_TIMEOUT`] passes, and writes the last one to `out`. Returns
    /// whether the window settled.
    pub fn write_settled(address: usize, out: &Path) -> Result<bool> {
        let hwnd = hwnd(address);
        let deadline = Instant::now() + SETTLE_TIMEOUT;
        let mut last = capture(hwnd)?;
        let settled = loop {
            std::thread::sleep(CAPTURE_GAP);
            let next = capture(hwnd)?;
            let same = next == last;
            last = next;
            if same {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
        };
        let blank = last
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&[blue, green, red, _]| [blue, green, red] == [0, 0, 0]);
        if blank {
            bail!("the window captured black: it drew nothing");
        }
        write_png(&last, out)?;
        Ok(settled)
    }

    /// The client area through `PrintWindow` with `PW_RENDERFULLCONTENT`,
    /// which reads the compositor's copy of a cloaked window without
    /// showing, moving or activating it.
    fn capture(hwnd: HWND) -> Result<Frame> {
        let mut rect = RECT::default();
        // SAFETY: an out-pointer to a local, on a live window handle.
        unsafe { GetClientRect(hwnd, &raw mut rect) }.context("reading the client rect")?;
        let (width, height) = (rect.right, rect.bottom);
        if width <= 0 || height <= 0 {
            bail!("the window has no client area ({width}x{height})");
        }
        let pixels = usize::try_from(width)? * usize::try_from(height)?;
        let mut bgra = vec![0u8; pixels * 4];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>())?,
                biWidth: width,
                // Negative: top-down rows.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let flags = PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | PW_RENDERFULLCONTENT);
        let rows = u32::try_from(height)?;
        // SAFETY: the DCs and bitmap are created, used and released here, on
        // a live window; `bgra` holds the bitmap's full size in the format
        // `info` describes.
        let (printed, lines) = unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let previous = SelectObject(dc, bitmap.into());
            let printed = PrintWindow(hwnd, dc, flags);
            SelectObject(dc, previous);
            let bits = Some(bgra.as_mut_ptr().cast());
            let lines = GetDIBits(dc, bitmap, 0, rows, bits, &raw mut info, DIB_RGB_COLORS);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            (printed.as_bool(), lines)
        };
        if !printed {
            bail!("PrintWindow failed on the shot window");
        }
        if lines != height {
            bail!("GetDIBits copied {lines} of {height} rows");
        }
        check_out_of_the_way(hwnd)?;
        Ok(Frame {
            width: u32::try_from(width)?,
            height: rows,
            bgra,
        })
    }

    /// Fails unless the window is still cloaked and not the foreground
    /// window: the shot must never show on screen or take the user's focus.
    fn check_out_of_the_way(hwnd: HWND) -> Result<()> {
        let mut cloaked: u32 = 0;
        let size = u32::try_from(size_of::<u32>())?;
        // SAFETY: an out-pointer to a local of the size passed, on a live
        // window handle.
        unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size) }
            .context("reading the window's cloaked state")?;
        if cloaked == 0 {
            bail!("the shot window is not cloaked, so it may show on screen");
        }
        // SAFETY: a plain query.
        if unsafe { GetForegroundWindow() } == hwnd {
            bail!("the shot window became the foreground window");
        }
        Ok(())
    }

    /// Writes `frame` to `out` as an RGBA PNG; the capture's alpha is
    /// undefined, so every pixel is written opaque.
    fn write_png(frame: &Frame, out: &Path) -> Result<()> {
        let mut rgba = Vec::with_capacity(frame.bgra.len());
        for &[blue, green, red, _] in frame.bgra.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[red, green, blue, u8::MAX]);
        }
        let file =
            std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
        let mut encoder =
            png::Encoder::new(std::io::BufWriter::new(file), frame.width, frame.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().context("writing the PNG header")?;
        writer
            .write_image_data(&rgba)
            .context("writing the PNG pixels")?;
        writer.finish().context("finishing the PNG")
    }
}

/// The shot drives and reads a Win32 window.
#[cfg(not(windows))]
mod win32 {
    use std::path::Path;

    use anyhow::{Result, bail};
    use gpui::Window;

    pub fn window_address(_window: &Window) -> Result<usize> {
        bail!("the shot reads a Win32 window's pixels, so it runs on Windows only")
    }

    pub fn click(_address: usize, _at: (i32, i32)) -> Result<()> {
        bail!("the shot clicks a Win32 window, so it runs on Windows only")
    }

    pub fn wheel_down(_address: usize, _at: (i32, i32), _notches: i16) -> Result<()> {
        bail!("the shot scrolls a Win32 window, so it runs on Windows only")
    }

    pub fn write_settled(_address: usize, _out: &Path) -> Result<bool> {
        bail!("the shot reads a Win32 window's pixels, so it runs on Windows only")
    }
}

/// The fixture is parsed before the window opens, so a change to the wire
/// shape fails here rather than in a PNG nobody looks at.
#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;

    #[test]
    fn every_view_has_a_fixture() {
        for view in View::ALL {
            let built = Fixture::build(view, Utc::now());
            assert!(
                built.is_ok(),
                "the {} fixture: {:?}",
                view.name(),
                built.err()
            );
        }
    }

    #[test]
    fn a_message_that_is_malformed_does_not_parse() {
        let malformed = parse_message(json!({ "type": "repos" }));
        assert!(
            malformed.is_err(),
            "a repos message without its repos field parsed"
        );
    }

    #[test]
    fn main_compact_seeds_compact_density() {
        let dir = scratch_dir("main-compact");
        shot(View::MainCompact, dir.clone())
            .prepare()
            .expect("preparing the main-compact shot");
        let file = dir.join("native-ui.json");
        let text = std::fs::read_to_string(&file).expect("the layout the shot saved");
        let layout: Value = serde_json::from_str(&text).expect("the saved layout parses");
        assert_eq!(
            layout
                .pointer("/general/leaf_density")
                .and_then(Value::as_str),
            Some("compact"),
            "the shot saved {text}"
        );
    }

    #[test]
    fn main_clears_saved_ui_state() {
        let dir = scratch_dir("main-clears");
        shot(View::MainCompact, dir.clone())
            .prepare()
            .expect("preparing the main-compact shot");
        let file = dir.join("native-ui.json");
        assert!(file.exists(), "the main-compact shot saved no layout");
        shot(View::Main, dir.clone())
            .prepare()
            .expect("preparing the main shot");
        assert!(!file.exists(), "the main shot left a saved layout behind");
    }

    /// A shot whose layout file lands in a `.ui` folder of its own under the
    /// repo's `.tmp/`, named after the test that asked for it.
    fn shot(view: View, ui_dir: PathBuf) -> Shot {
        Shot {
            view,
            out: ui_dir.join("shot.png"),
            ui_dir,
        }
    }

    /// `.tmp/shot-tests/<name>/.ui` under the repo root.
    fn scratch_dir(name: &str) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("the native client's folder has no repo root two levels up");
        root.join(".tmp").join("shot-tests").join(name).join(".ui")
    }
}
