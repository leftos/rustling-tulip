//! Native (GPUI) rustling-tulip client: the daemon's tabs and split panes for
//! this client, each pane a session rendered with `alacritty_terminal`,
//! beside a sidebar of every session.
//!
//! The binary opens [`open_main_window`]; the UI specs build a [`RootView`]
//! over their own transport with [`RootView::with_transport`].

mod accounts;
mod accounts_settings;
mod accounts_view;
mod activating_press;
mod activity_bar;
mod activity_track;
mod agent_options;
mod agent_options_view;
mod answer_docs;
pub mod appearance;
mod appearance_stops;
mod appearance_view;
mod assets;
mod branch_fate;
pub mod builtin_themes;
mod buttons;
mod changes_view;
pub mod chat;
mod chat_cards;
mod chat_full_result;
mod chat_select;
mod chat_tail;
mod chat_view;
mod chat_waiting;
mod cleanup_failed;
mod cleanup_failed_view;
pub mod clipboard;
#[cfg_attr(
    not(any(test, windows)),
    expect(
        dead_code,
        reason = "only Windows reads a copied bitmap off the clipboard"
    )
)]
mod clipboard_image;
mod combobox;
pub mod completion;
mod connection;
pub mod connection_picker;
mod connection_picker_view;
pub mod contrast;
mod copied;
mod copy_text;
mod costs;
mod costs_round;
mod costs_tab;
mod costs_view;
mod dashboard;
mod dashboard_band_view;
mod dashboard_compact;
mod dashboard_compact_view;
mod dashboard_facts;
mod dashboard_lanes;
mod dashboard_lanes_view;
mod dashboard_rows;
mod dashboard_tab;
mod dashboard_view;
mod device_pairing;
mod device_pairing_view;
mod devices;
mod devices_view;
pub mod diff_model;
mod diff_tab;
mod diff_tab_view;
pub mod diff_view;
mod diff_wrap;
mod discard_confirm;
mod dispatch_menu;
mod dispatch_runs;
mod dispatch_view;
mod drag;
#[cfg(feature = "driver")]
pub mod driver;
pub mod driver_gate;
mod driver_id;
pub mod ellipsis;
mod fetch_dialog;
mod fetch_dialog_view;
mod fetch_link;
pub mod file_fetch;
mod file_fetch_view;
mod folder_picker;
mod folder_unpack;
mod follow_tab_view;
pub mod fonts;
mod footer;
mod fuzzy;
mod gate_log;
mod gate_log_view;
mod gates;
mod gates_view;
mod grid_view;
mod header_tip;
mod history;
mod history_view;
mod host_path_prompt;
mod host_path_prompt_view;
mod host_rebind;
mod host_rebind_view;
mod host_update;
mod host_update_dialog;
mod hosts;
mod html_media;
pub mod keyboard;
mod keys;
pub mod launch_last;
mod layout_chooser;
mod layout_chooser_view;
mod layout_picker;
mod linear_card;
mod linear_card_view;
mod linear_settings;
mod link_menu;
mod link_menu_view;
mod links;
mod live_times;
pub mod logging;
mod md_blocks;
mod mouse;
mod move_panes;
mod move_panes_view;
mod needs_you;
mod needs_you_view;
mod net;
mod notice_view;
mod notices;
mod notify;
pub mod offscreen;
mod open;
mod open_view;
mod overlay_owner;
mod pairing;
mod pairing_view;
pub mod palette;
mod pane_close;
mod pane_close_view;
mod pane_header_fit;
mod pane_menu;
mod paste_upload;
mod path_box;
pub mod perf_pills;
mod perf_pills_view;
pub mod phone;
pub mod plan;
mod plan_detail;
mod plan_start;
mod plan_tab;
mod plan_view;
mod pointer_focus;
mod popout_view;
mod popouts;
mod presence;
mod preset_launch;
mod preset_prompts;
pub(crate) mod preset_wizard;
mod preset_wizard_view;
mod quick_jump;
mod quick_jump_view;
mod quit;
mod quit_view;
mod recover;
mod recover_view;
pub mod remote_access;
pub(crate) mod remote_mode;
pub mod remote_update;
mod repo_add;
mod repo_remove;
mod repo_remove_view;
mod run_confirm;
mod runtime_icon;
mod sc_writes;
mod scrollback_load;
mod scrollbar;
mod section;
mod session_actions;
#[cfg(windows)]
mod session_end;
mod session_menu;
mod settings_search;
mod settings_view;
pub mod shell_choice;
mod shell_dialog;
mod shell_lines;
mod shell_marks;
mod shell_view;
mod sidebar;
mod sidebar_view;
mod sound;
mod source_control;
mod source_control_view;
mod spawn_form;
mod spawn_preview;
mod spawn_view;
mod spawns;
pub mod ssh;
pub mod ssh_inproc;
pub mod start_guard;
mod start_guard_view;
mod stash_view;
mod stashes;
mod status_glyph;
mod stretchtext;
mod subagent_view;
mod subagents;
mod summarizer_settings;
mod summary;
mod summary_view;
pub mod syntax;
mod tab_bar;
mod tab_close;
mod tab_close_view;
mod tab_menu;
mod tab_name;
mod tab_opens;
mod tabs;
pub mod target;
mod taskbar_badge;
#[cfg(test)]
pub(crate) mod temp_dir;
mod term;
mod term_input;
mod term_view;
mod text_input;
mod text_select;
mod theme;
pub mod theme_store;
pub mod theme_tokens;
pub mod themes;
mod themes_view;
pub mod toast_activation;
mod toast_stack;
mod toast_view;
mod toast_window;
mod tool_links;
mod touch_edit;
mod transcript_log_view;
mod transcript_view;
pub mod ui_theme;
mod undo;
mod undo_view;
pub mod update;
#[cfg(windows)]
mod update_quit;
mod update_view;
mod viewer_find;
mod viewer_header_fit;
mod viewer_md_view;
mod viewer_menu;
mod viewer_tab;
mod viewer_tab_view;
mod viewer_text;
mod vscode_suggestion;
mod vscode_suggestion_view;
mod whats_new_view;
mod window_layouts;
pub mod window_order;
mod window_state;
mod window_title;
mod work_strip;
mod workspace_creator;
mod workspace_creator_view;
mod worktrees_manager;
mod worktrees_manager_view;

use crate::driver_id::DriverId as _;
use crate::fonts::ui_px;
use alacritty_terminal::vte::ansi::CursorShape;
use anyhow::Context as _;
use daemon_client::device_tokens::DeviceTokenStore;
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::future::LocalBoxFuture;
use gpui::{
    AnyElement, AnyView, AnyWindowHandle, App, AsyncWindowContext, Bounds, ClickEvent, Context,
    CursorStyle, DisplayId, Div, ElementId, ElementInputHandler, FocusHandle, FontWeight,
    InputHandler, KeyDownEvent, Keystroke, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Stateful, StyledText, Task,
    WeakEntity, Window, WindowBounds, WindowHandle, WindowId, WindowOptions, div, point,
    prelude::*, px, size,
};
use protocol::{
    AppearanceOverrides, ClientMessage, DaemonMessage, GridNode, PaneDropEdge, PaneFollow,
    RepoEntry, SessionMode, SessionSnapshot, SuggestTarget, TabContent, TabEntry,
    VscodeWorkspaceSuggestion,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::appearance::AppearanceChange;
use crate::appearance_view::AppearanceEditor;
use crate::changes_view::ChangesUi;
use crate::chat_cards::CardKey;
use crate::connection::{DotKind, Footer, RESTART_LABEL};
use crate::connection_picker::{PeerSource, SshTester, SystemPeers, SystemSsh};
use crate::connection_picker_view::ConnectionPickerDialog;
use crate::copied::Copied;
use crate::drag::DragPayload;
use crate::fetch_dialog_view::FetchDialog;
use crate::footer::{CountSpan, StopConfirm, flyout_rows, status_counts};
use crate::grid_view::{PaneSlot, RetryGate, divider_ratio};
use crate::host_path_prompt_view::HostPathDialog;
use crate::hosts::{HostConn, Hosts, PaneForgets};
use crate::link_menu::LinkMenu;
use crate::needs_you_view::moves_needs_you;
use crate::notice_view::MODAL_RADIUS;
use crate::notices::Notices;
use crate::notify::SystemNotifier;
use crate::overlay_owner::{Overlay, OverlayOwners};
use crate::phone::key_grid::GridKey;
use crate::phone::quick_replies::{ReplyGroup, ReplySet};
use crate::popout_view::PopoutView;
use crate::popouts::{POPOUT_CASCADE, POPOUT_MIN_SIZE, POPOUT_SIZE, Popouts};
use crate::quit_view::{ExitView, Quitter};
use crate::remote_mode::Capabilities;
use crate::repo_remove::RepoRemove;
use crate::run_confirm::RunConfirm;
use crate::section::flyout_section;
use crate::session_actions::{
    Duplicates, HEADLESS_UNSUPPORTED_TIP, HeaderStopConfirm, Prefills, self_exited,
};
use crate::session_menu::popover_frame;
use crate::session_menu::{ContainerMenu, DeleteDialog, SessionMenu, ShellMenu, ShellSheet};
use crate::shell_dialog::PendingQuickShell;
use crate::shell_view::ShellDialog;
use crate::sidebar::{
    SavedKeyClash, SidebarModel, UiState, can_attach, fold_all_target, load_ui_state,
    normalize_fs_path, save_ui_state, session_fold_states,
};
use crate::source_control::ScModel;
use crate::spawn_form::{BranchCache, Lock, Target};
use crate::spawn_view::{SpawnEntry, SpawnModal};
use crate::spawns::PendingSpawns;
use crate::stash_view::StashUi;
use crate::status_glyph::{GlyphSize, glyph_view};
use crate::tab_bar::{Rename, TabMenu};
use crate::tabs::{
    BindTarget, HostedSession, PaneTarget, Placement, SessionRef, TabsModel, auto_grid_resends,
    find_tab_containing_session, find_tab_following, find_tab_following_run_subagent,
    find_tab_following_subagent, is_auto_grid, tab_pills,
};
use crate::target::HostKey;
use crate::term::ShellCommand;
use crate::term_view::{PaneEvent, ScrollbackReply};
use crate::themes_view::ThemesModal;
use crate::ui_theme::{UiTheme, theme};
use crate::undo::UndoShelf;
use crate::vscode_suggestion::VscodeSuggestions;
use crate::whats_new_view::WhatsNew;
use crate::window_layouts::WindowLayouts;
use crate::window_state::{MinimizedForUpdate, RestoreRect, WindowState};
use crate::workspace_creator_view::WorkspaceCreatorDialog;

pub use crate::activity_track::{
    BarRun, HoldTick, LegendEntry, LegendMark, RunKind, Track, legend as activity_track_legend,
};
pub use crate::assets::Assets;
pub use crate::changes_view::{
    DiscardConfirmView, ScAction, ScBucketRow, ScButton, ScFileRow, ScFolderRow, ScTreeRow,
};
pub use crate::clipboard_image::{BitmapReader, set_bitmap_reader};
pub use crate::connection::Connection;
pub use crate::dashboard::DashboardEntry;
pub use crate::dashboard_band_view::enable_band_probe;
pub use crate::dashboard_compact::{
    COMPACT_EMPTY_TEXT, ChipKind, CompactBlock, CompactChip, CompactRow, Tally,
};
pub use crate::dashboard_lanes::{
    ANSWER_IN_NEED_YOU, Lane, LaneBar, Lanes, NO_LIVE_HEADING, NoLiveRow, SHOW_ALL_LANES,
};
pub use crate::dashboard_rows::{
    AskBlock, AskBox, AskChoice, Columns as DashboardColumns, DrawerCells, DrawerLine,
    HeaderFigures, NestedRow, QueueChip, ReleaseFigure, RowCells,
};
pub use crate::diff_tab::{
    BINARY_TEXT, DiffTabBody, DiffTabHeader, EMPTY_TEXT, FINAL_NEWLINE_NOTE, LINE_ENDINGS_NOTE,
    LOADING_TEXT as DIFF_LOADING_TEXT, OPEN_FAILED_TITLE as DIFF_OPEN_FAILED_TITLE, WHITESPACE_TIP,
};
pub use crate::drag::{Side, SidebarRow};
pub use crate::footer::{LogPaths, log_paths};
pub use crate::grid_view::{HeaderChip, HeaderChipKind, POPPED_OUT_NOTE, PaneHeaderParts};
pub use crate::history::{
    CommitDetailView, CommitRow, DetailFile, DetailPane, ForgeButton, HistoryBlock, HistoryBody,
    MoreRow,
};
pub use crate::host_update_dialog::{HostUpdateDialogView, HostUpdateSession};
pub use crate::linear_card::TitleChip;
pub use crate::link_menu_view::ChatFileLink;
pub use crate::needs_you_view::NeedsYouEntry;
pub use crate::net::{
    EnsureFuture, HandshakeInfo, NATIVE_PROTOCOL_VERSIONS, NetCommand, NetDeps, NetEvent,
    OpenLocalFuture, OpenSshFuture, StopFuture, spawn_with as spawn_net,
};
pub use crate::notices::{
    ActionFailedNotice, CheckoutChoice, CheckoutPrompt, PhoneNotice, TOAST_LIFETIME, Toast,
    ToastAction, ToastKind, ToastSpec, toast_action_selector,
};
pub use crate::notify::{Notifier, NotifyState, PairingActionSink, SilentNotifier};
pub use crate::open::{LinkAction, OpenFailure, Opener};
pub use crate::pairing::{
    DialogPhase, DialogView, PairingAction, PairingState, PairingToast, QrMatrix, WaitingRow,
    approve_message, deny_message,
};
pub use crate::popouts::{OpenOutcome, PopoutKey, SavedPopout};
pub use crate::presence::{IdleReader, set_idle_reader};
pub use crate::preset_wizard::{LaunchButton, NextButton};
pub use crate::quit_view::QuitFn;
pub use crate::recover_view::RecoverRow;
pub use crate::runtime_icon::RuntimeIcon;
pub use crate::scrollbar::Thumb;
pub use crate::settings_view::LaunchCommandRow;
pub use crate::settings_view::UserHooksRow;
pub use crate::shell_marks::{ShellDot, ShellStatus};
pub use crate::sidebar::{
    Activity, Container, ContainerKind, DEFAULT_WIDTH as SIDEBAR_DEFAULT_WIDTH, DETACHED_BANNER,
    Leaf, LeafState, RepoFilter, SidebarView, resume_all_label,
};
pub use crate::sound::{BundledSound, Clip, ClipSource, NotifyKind, SilentSounder, Sounder};
pub use crate::source_control::{Bucket, ScKey};
pub use crate::source_control_view::{ScContext, ScPanel, ScPickerRow, ScSectionRow};
pub use crate::spawns::{OpenIn, PaneAim};
pub use crate::stash_view::{
    ScStashPush, ScStashRow, ScStashes, StashAction, StashButton, StashDropView,
};
pub use crate::subagents::fold_tip;
pub use crate::tabs::{TabBadge, TabPill};
pub use crate::taskbar_badge::{BadgeOverlay, NoTaskbarBadge, TaskbarBadge};
pub use crate::text_input::{TextInput, bind_keys};
pub use crate::toast_stack::WIDTH as TOAST_CARD_WIDTH;
pub use crate::toast_stack::{AppToast, AppToastKind, SessionKey, WorkArea, key_of};
pub use crate::toast_view::{
    CardText, TextMeasure, TextRole, ToastPresses, TypedRow, card_height, toast_card,
};
pub use crate::toast_window::{NoToastPlacer, PhysicalRect, SystemToastPlacer, ToastPlacer};
pub use crate::transcript_view::TranscriptView;
pub use crate::undo::{TabSnapshot, UndoEntry};
pub use crate::viewer_tab::{
    MarkdownMode, OPEN_FAILED_TITLE as VIEWER_OPEN_FAILED_TITLE, ViewerLoad, ViewerOrigin,
    ViewerTab,
};
pub use crate::window_state::{FirstShow, MinimizedQuery};
pub use crate::worktrees_manager_view::{WorktreesButton, WorktreesRow};

const PADDING: f32 = 6.0;
/// Thickness of the drag handles between the sidebar and the tabs, and
/// between the source-control panel's sections.
pub const DIVIDER_WIDTH: f32 = 4.0;
/// The gap between two pane cards, which is their divider's drag handle,
/// and the padding round a tab's grid of cards.
pub const PANE_GUTTER: f32 = 6.0;
/// How long tab font steps and window moves wait before the layout is
/// written out.
const UI_SAVE_DEBOUNCE: Duration = Duration::from_millis(500);
/// How long a window resize waits before an automatic grid re-picks its
/// columns: long enough that a drag is one re-pick, short enough that letting
/// go of the window edge settles within a quarter second.
const AUTO_GRID_RESIZE_DEBOUNCE: Duration = Duration::from_millis(250);
/// The toast a session appearance change the daemon refused raises.
const APPEARANCE_FAILED_TITLE: &str = "Couldn't change the appearance";
/// The toast a launch-last branch wait raises when the daemon stays silent.
const LAUNCH_LAST_TIMEOUT_TITLE: &str = "Couldn't pick a branch name for launch-last";
const LAUNCH_LAST_TIMEOUT_DETAIL: &str =
    "The daemon didn't answer in time. Try again, or use the spawn dialog.";
/// This client's log file, under `<config dir>/logs/`.
pub const LOG_FILE: &str = "native.log";

/// Where the terminals read the time, for their scrollback timeouts.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// Asks the user for one folder, opening at the given folder when there is
/// one; resolves to `None` when they cancel or the picker fails.
pub type FolderPicker =
    Rc<dyn Fn(&mut App, Option<PathBuf>) -> LocalBoxFuture<'static, Option<PathBuf>>>;

/// The file types a file picker offers: the filter's name and the
/// extensions it lets through, without dots; no extensions offers every
/// file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

impl FileFilter {
    #[must_use]
    pub fn new(name: &str, extensions: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            extensions: extensions.iter().map(|ext| (*ext).to_owned()).collect(),
        }
    }
}

/// Asks the user for one file of the filter's types, opening at the given
/// folder when there is one; resolves to `None` when they cancel or the
/// picker fails. The workspace creator's Browse and the preset wizard's file
/// pickers call it.
pub type FilePicker =
    Rc<dyn Fn(&mut App, Option<PathBuf>, FileFilter) -> LocalBoxFuture<'static, Option<PathBuf>>>;

/// Asks the user where to save a file of the filter's type, opening at the
/// given folder when there is one with the suggested file name filled in;
/// resolves to `Ok(None)` when they cancel and to the picker's error when it
/// fails. The Themes modal's Export calls it.
pub type SavePicker = Rc<
    dyn Fn(
        &mut App,
        Option<PathBuf>,
        String,
        FileFilter,
    ) -> LocalBoxFuture<'static, Result<Option<PathBuf>, String>>,
>;

/// Which of this PC's pickers [`RootView::pick_local`] asks, and for a file
/// the types it offers.
#[derive(Debug, Clone)]
pub(crate) enum Pick {
    Folder,
    File(FileFilter),
}

/// Opens the connection to `target`'s host: the sender its commands go to
/// and the receiver its events arrive on.
pub type Transport =
    Rc<dyn Fn(&target::Target) -> (UnboundedSender<NetCommand>, UnboundedReceiver<NetEvent>)>;

/// Which client a `RootView` serves: the desktop app, with This PC, or the
/// phone app, which reaches only saved remote hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootShape {
    /// The desktop app: This PC's connection, its tabs and layout.
    Desktop,
    /// The phone app: saved remote hosts only, and no presence report.
    Phone,
}

/// A file fetch the phone saved, waiting for the phone's root to record it
/// in its index of kept copies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneFetched {
    /// The host's folder under the copies folder.
    pub host: String,
    /// The path the fetch asked the host for.
    pub host_path: String,
    /// The copy's path relative to the copies folder, `/` separated.
    pub local_path: String,
    /// The file's size in bytes.
    pub size: u64,
    /// The host as the fetch's toasts name it.
    pub host_label: String,
}

/// What came for a stat the phone sent about a kept copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PhoneStatAnswer {
    /// The host's `PathStat`: what the path names, its size and modified
    /// time.
    Stat {
        kind: protocol::PathKind,
        size: u64,
        modified: Option<i64>,
    },
    /// The host started over before it answered, so no answer will come.
    Dropped,
}

/// The stats the phone sent about its kept copies, by id, apart from the
/// desktop's link stats: the root view takes an answer to one of these ids
/// before the desktop's stat handling sees it, and the phone drains what
/// came. An id stays until its answer or its host's next `Welcome`, so a
/// late answer the phone no longer waits for is still kept from the
/// desktop's handling.
#[derive(Debug, Default)]
pub(crate) struct PhoneStats {
    out: HashMap<String, HostKey>,
    came: Vec<(String, PhoneStatAnswer)>,
}

impl PhoneStats {
    /// The phone sent `host` the stat `id`.
    pub(crate) fn register(&mut self, host: &HostKey, id: &str) {
        self.out.insert(id.to_owned(), host.clone());
    }

    /// Takes `host`'s answer to the stat `id`; `false` when `id` is not a
    /// phone stat out to `host`.
    pub(crate) fn answer(&mut self, host: &HostKey, id: &str, answer: PhoneStatAnswer) -> bool {
        if self.out.get(id) != Some(host) {
            return false;
        }
        self.out.remove(id);
        self.came.push((id.to_owned(), answer));
        true
    }

    /// `host` said `Welcome` again: every stat out to it is dropped
    /// unanswered. Returns whether any was.
    pub(crate) fn host_reset(&mut self, host: &HostKey) -> bool {
        let dropped: Vec<String> = self
            .out
            .iter()
            .filter(|(_, out_host)| *out_host == host)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &dropped {
            self.out.remove(id);
            self.came.push((id.clone(), PhoneStatAnswer::Dropped));
        }
        !dropped.is_empty()
    }

    /// What came since the last drain.
    pub(crate) fn drain(&mut self) -> Vec<(String, PhoneStatAnswer)> {
        std::mem::take(&mut self.came)
    }
}

/// What a path tapped on the phone opens once its host said what it names,
/// queued for the phone's root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PhoneOpen {
    /// A folder: the browser opens at `path` on `host`, while the page of
    /// `session`, where it was tapped, shows.
    Folder {
        host: HostKey,
        session: Option<String>,
        path: String,
    },
    /// Nothing on the host: the page of `session` on `host`, where it was
    /// tapped, says `note` while it shows.
    Missing {
        host: HostKey,
        session: Option<String>,
        note: String,
    },
}

impl RootView {
    /// Queues `open`, what a tapped path names, for the phone's root.
    pub(crate) fn phone_open(&mut self, open: PhoneOpen, cx: &mut Context<Self>) {
        self.phone_opens.push(open);
        cx.notify();
    }

    /// What tapped paths opened since the last take.
    pub(crate) fn take_phone_opens(&mut self) -> Vec<PhoneOpen> {
        std::mem::take(&mut self.phone_opens)
    }

    /// Queues the phone's saved file fetch `saved` for the phone's root,
    /// which records it as it observes this view.
    pub fn phone_file_saved(&mut self, saved: PhoneFetched, cx: &mut Context<Self>) {
        self.phone_fetched.push(saved);
        cx.notify();
    }

    /// The phone's saved file fetches queued since the last take.
    pub(crate) fn take_phone_fetched(&mut self) -> Vec<PhoneFetched> {
        std::mem::take(&mut self.phone_fetched)
    }

    /// Where `native-ui.json` and the phone's other files live; `None` keeps
    /// them in memory only.
    pub(crate) fn ui_dir(&self) -> Option<&Path> {
        self.ui_dir.as_deref()
    }

    /// The folder fetched files are saved under, or why it could not be
    /// resolved.
    pub(crate) fn remote_files_root(&self) -> Result<&Path, &str> {
        match &self.remote_files_root {
            Ok(root) => Ok(root),
            Err(err) => Err(err),
        }
    }
}

/// What the root view talks to and where it keeps its files.
pub struct RootDeps {
    /// Opens a connection to a host: the network thread (or a spec's fake
    /// daemon) behind it.
    pub open_host: Transport,
    /// Where `native-ui.json` is loaded from and saved to; `None` keeps the
    /// layout in memory only.
    pub ui_dir: Option<PathBuf>,
    /// The flyout's files, or why the config dir could not be resolved.
    pub paths: Result<LogPaths, String>,
    /// The session to focus once the layout and the sessions arrive.
    pub wanted: Option<String>,
    pub now: Clock,
    /// Quits the app once the quit flow is done.
    pub quit: QuitFn,
    /// Opens the links Ctrl+click picks in the terminals, on background
    /// threads.
    pub open: Arc<dyn Opener>,
    /// Shows the OS notifications attention events fire, on background
    /// threads.
    pub notify: Arc<dyn Notifier>,
    /// Places the app's own toast windows on the screen.
    pub toast_placer: Arc<dyn ToastPlacer>,
    /// Plays the Needs you sound and Settings' preview of it, on background
    /// threads.
    pub sound: Arc<dyn Sounder>,
    /// Puts the App title count on the main window's taskbar button.
    pub badge: Rc<dyn TaskbarBadge>,
    /// Asks for a folder: the Shell… dialog's and the Worktrees tab's
    /// Browse, and Add repo.
    pub pick_folder: FolderPicker,
    /// Asks for a file: the workspace creator's `.code-workspace` Browse and
    /// the preset wizard's file pickers.
    pub pick_file: FilePicker,
    /// Asks where to save a file: the Themes modal's Export.
    pub pick_save: SavePicker,
    /// Reads and switches whether this PC starts the daemon at login: the
    /// Remote access page's toggle.
    pub autostart: Arc<dyn remote_access::Autostart>,
    /// The device tokens this PC holds per tailnet host: the same store the
    /// network thread dials with. The host picker reads it for its "Not
    /// paired" tags and Forget deletes from it.
    pub tokens: Arc<dyn DeviceTokenStore>,
    /// Checks for, starts and reads back updates: the footer's notice,
    /// Settings' update rows and the toast after an update.
    pub updater: Arc<dyn update::Updater>,
    /// How this start opens: after two panicked starts it closes the tabs
    /// This PC sends, and after three it also sets the UI settings aside.
    pub start_mode: start_guard::StartMode,
    /// Asks whether a window is minimized, as a quit for an update records it.
    pub is_minimized: MinimizedQuery,
    /// Which client this root serves.
    pub shape: RootShape,
}

/// What a live window, the desktop's or the phone's, reads its hosts and
/// files through: the network thread, the device token store it dials with,
/// and the config dir's layout and log files.
pub(crate) struct LiveSeams {
    /// Opens a host's connection on the network thread.
    pub(crate) open_host: Transport,
    /// Where `native-ui.json` lives; `None` when the config dir is unknown.
    pub(crate) ui_dir: Option<PathBuf>,
    /// The flyout's files, or why the config dir could not be resolved.
    pub(crate) paths: Result<LogPaths, String>,
    /// The device tokens the network thread dials tailnet hosts with.
    pub(crate) tokens: Arc<dyn DeviceTokenStore>,
}

/// The live seams over the config dir and the system's token store, the
/// network thread saying it is `kind` in `Hello`.
pub(crate) fn live_seams(kind: protocol::ClientKind) -> LiveSeams {
    let config_dir = daemon_client::config_dir();
    let ui_dir = match &config_dir {
        Ok(dir) => Some(dir.clone()),
        Err(err) => {
            tracing::warn!("sidebar layout will not be saved: {err:#}");
            None
        }
    };
    let tokens = net::device_token_store();
    let net_tokens = Arc::clone(&tokens);
    let open_host: Transport = Rc::new(move |target: &target::Target| {
        let (out_tx, out_rx) = unbounded();
        let (in_tx, in_rx) = unbounded();
        net::spawn(target.clone(), Arc::clone(&net_tokens), out_rx, in_tx, kind);
        (out_tx, in_rx)
    });
    LiveSeams {
        open_host,
        ui_dir,
        paths: config_dir
            .map(|dir| log_paths(&dir))
            .map_err(|err| format!("config folder unavailable: {err:#}")),
        tokens,
    }
}

/// Opens the client's window on a live daemon connection, focusing
/// `wanted_session` once it arrives. A driven run (`drive`, which the driver
/// gate decided) starts the driver endpoint once the window is open. A client
/// an update started (`updated`) keeps the windows minimized that were when it
/// quit.
pub fn open_main_window(
    wanted_session: Option<String>,
    drive: bool,
    start_mode: start_guard::StartMode,
    updated: bool,
    cx: &mut App,
) {
    bind_keys(cx);
    fonts::register_bundled(cx);
    let offscreen = offscreen::requested();
    let (saved, minimized) = saved_start(updated, offscreen);
    let show = first_show(offscreen, minimized.main, true);
    let opened = cx.open_window_sync(
        show.options(window_placement(saved.as_ref(), cx)),
        move |window, cx| {
            if offscreen {
                offscreen::show_cloaked(window, WINDOW_SIZE);
            }
            show.begin(window);
            #[cfg(windows)]
            session_end::install(window);
            let root = cx.new(|cx| {
                let mut root = RootView::new(wanted_session, start_mode, window, cx);
                root.reopen_minimized(minimized.popouts);
                root
            });
            #[cfg(windows)]
            update_quit::watch(&root, cx);
            if drive {
                start_driver(window, &root, cx);
            }
            root
        },
    );
    if let Err(err) = opened {
        tracing::error!("opening window: {err:#}");
        start_guard::note_window_failed();
        cx.quit();
        return;
    }
    // Activating the app would restore a minimized window.
    if show == FirstShow::InFront {
        cx.activate(true);
    }
}

/// How a window first shows: cloaked in an `offscreen` run, else minimized
/// when it was, else in front (`activate`) or without taking the focus.
fn first_show(offscreen: bool, minimized: bool, activate: bool) -> FirstShow {
    if offscreen {
        FirstShow::Cloaked
    } else if minimized {
        FirstShow::Minimized
    } else if activate {
        FirstShow::InFront
    } else {
        FirstShow::Unfocused
    }
}

/// Starts the driver endpoint on the main window.
#[cfg(all(feature = "driver", windows))]
fn start_driver(window: &mut Window, root: &gpui::Entity<RootView>, cx: &mut App) {
    driver::endpoint::start(window, root, cx);
}

/// The driver endpoint is a Win32 named pipe; the gate refuses a driven run
/// in a build without the driver, so only a non-Windows driver build gets
/// here.
#[cfg(not(all(feature = "driver", windows)))]
fn start_driver(_window: &mut Window, _root: &gpui::Entity<RootView>, _cx: &mut App) {
    tracing::error!("the driver endpoint runs on Windows only; this run is not driven");
}

/// What `native-ui.json` says of this start, if the config dir resolves: the
/// main window's saved place, and the windows an update's restart keeps
/// minimized, which are taken from the file. A cloaked window opens as it
/// always has, so an `offscreen` run leaves the file alone.
fn saved_start(updated: bool, offscreen: bool) -> (Option<WindowState>, MinimizedForUpdate) {
    let (window, minimized) = if offscreen {
        (None, None)
    } else {
        match daemon_client::config_dir() {
            Ok(dir) => window_state::take_saved_start(&dir),
            Err(err) => {
                tracing::warn!("the window opens at its default place: {err:#}");
                (None, None)
            }
        }
    };
    let minimized = window_state::start_minimized(minimized, updated, offscreen);
    (window, minimized)
}

/// The monitor and bounds the main window opens with, from `saved`.
fn window_placement(saved: Option<&WindowState>, cx: &App) -> (Option<DisplayId>, WindowBounds) {
    placement(saved, WINDOW_SIZE, cx)
}

/// `saved` as the visible frame gpui opens a window at, by the measures of the
/// monitor it opens on: the saved one when connected, else the primary. The
/// saved rect is used as it is, logged at warn, when they cannot be read.
#[cfg(windows)]
fn framed_place(saved: &WindowState, displays: &[(DisplayId, String)], cx: &App) -> WindowState {
    if saved.frame {
        return saved.clone();
    }
    let measures = cx
        .primary_display()
        .context("no primary monitor")
        .and_then(|primary| {
            let display = displays
                .iter()
                .find(|(_, uuid)| saved.display_uuid.as_ref() == Some(uuid))
                .and_then(|(id, _)| cx.find_display(*id))
                .unwrap_or_else(|| primary.clone());
            window_state::frame_measures(display.as_ref(), primary.as_ref())
        });
    match measures {
        Ok(measures) => window_state::to_frame(saved, &measures),
        Err(err) => {
            tracing::warn!("a saved window place is used without its frame: {err:#}");
            saved.clone()
        }
    }
}

/// `saved` as it is: only Windows' saved places may need converting.
#[cfg(not(windows))]
fn framed_place(saved: &WindowState, _displays: &[(DisplayId, String)], _cx: &App) -> WindowState {
    saved.clone()
}

/// The monitor and bounds a window opens with from `saved`: nothing saved
/// opens `(width, height)` centred on the primary monitor.
#[must_use]
pub fn placement(
    saved: Option<&WindowState>,
    (width, height): (u16, u16),
    cx: &App,
) -> (Option<DisplayId>, WindowBounds) {
    let displays: Vec<(DisplayId, String)> = cx
        .displays()
        .iter()
        .filter_map(|display| Some((display.id(), display.uuid().ok()?.to_string())))
        .collect();
    let default_size = size(px(width.into()), px(height.into()));
    let saved = saved.map(|saved| framed_place(saved, &displays, cx));
    let restore = window_state::restore_options(saved.as_ref(), &displays, default_size);
    let bounds = match restore.rect {
        RestoreRect::Centered(size) => Bounds::centered(None, size, cx),
        RestoreRect::At(bounds) => bounds,
    };
    let bounds = if restore.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    (restore.display, bounds)
}

/// The main window's size in logical pixels.
pub(crate) const WINDOW_SIZE: (u16, u16) = (1000, 640);

/// Where a pop-out opens: centred on `display_id`, moved right and down by
/// [`POPOUT_CASCADE`] for each pop-out opened before it.
fn popout_bounds(display_id: Option<DisplayId>, cascade: usize, cx: &App) -> Bounds<Pixels> {
    let (width, height) = POPOUT_SIZE;
    let mut bounds = Bounds::centered(display_id, size(px(width.into()), px(height.into())), cx);
    let steps = u16::try_from(cascade).unwrap_or(u16::MAX);
    let offset = px(f32::from(POPOUT_CASCADE) * f32::from(steps));
    bounds.origin += point(offset, offset);
    bounds
}

/// Where `window` is now, as `native-ui.json` keeps a window's place; `None`
/// while it is minimized or has no area, which is nowhere to reopen at.
fn window_place(window: &Window, cx: &App) -> Option<WindowState> {
    if window_state::is_minimized(window) {
        return None;
    }
    let display_uuid = window
        .display(cx)
        .and_then(|display| display.uuid().ok())
        .map(|uuid| uuid.to_string());
    window_state::to_window_state(window.window_bounds(), display_uuid)
}

/// Where a pop-out's window opens.
enum PopoutPlace {
    /// Opened by the user: at its cascade place on the main window's
    /// display, in front.
    Fresh,
    /// Reopened at launch from `native-ui.json`: at its saved place, else at
    /// its cascade place, behind the main window or `minimized`.
    Restored {
        window: Option<WindowState>,
        minimized: bool,
    },
}

/// A saved pop-out on its way to reopen at launch.
#[derive(Debug, Clone)]
struct ReturningPopout {
    saved: SavedPopout,
    /// Whether it was minimized when an update quit the app, read under the
    /// key it was saved with, whatever key it has since moved to.
    minimized: bool,
}

/// How far a launch's reopening of the pop-outs saved at the last quit has
/// come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopoutRestore {
    /// Waiting for the boot target's tab and session lists.
    Waiting,
    /// Over: nothing more reopens this launch.
    Done,
    /// Given up because the client left the target it booted onto first.
    /// The saved list is still that target's, kept as it is until a
    /// pop-out opens or closes here and the open set replaces it.
    Skipped,
}

/// How a closing pop-out leaves the saved list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SavedRemoval {
    /// Docked back, or never opened: forgotten at once.
    AtOnce,
    /// Its window closed: forgotten, but saved again should a quit start
    /// before the layout is next written, as Windows' "Close all windows"
    /// closes the pop-outs before the main window.
    UnlessQuitFollows,
}

/// A daemon `Error`: what it says, the request it answers and its code.
struct DaemonFailure<'a> {
    message: String,
    request_id: Option<&'a str>,
    code: Option<&'a str>,
}

/// What a pop-out window opens with, gathered from the root view.
struct PopoutOpening {
    key: PopoutKey,
    display_id: Option<DisplayId>,
    bounds: WindowBounds,
    show: FirstShow,
    /// The main window, when this one opens behind it.
    behind: Option<AnyWindowHandle>,
    title: String,
    /// What takes the keyboard in the window: the popped terminal, or a
    /// popped diff tab's view.
    focus: Option<gpui::FocusHandle>,
}

/// An open pop-out window and the title it shows.
struct PopoutWindow {
    handle: WindowHandle<PopoutView>,
    title: String,
}

/// Opens the window `opening` describes and records it on `root`; a window
/// that fails to open closes its pop-out again. A pop-out docked back (or
/// closed with the main window) before this ran opens nothing.
fn open_popout_now(root: &gpui::WeakEntity<RootView>, opening: PopoutOpening, cx: &mut App) {
    let still_open = root
        .read_with(cx, |root, _| root.popouts.is_open(&opening.key))
        .unwrap_or(false);
    if !still_open {
        tracing::debug!(key = ?opening.key, "pop-out closed before its window opened");
        return;
    }
    let PopoutOpening {
        key,
        display_id,
        bounds,
        show,
        behind,
        title,
        focus,
    } = opening;
    let (min_width, min_height) = POPOUT_MIN_SIZE;
    let view_root = root.clone();
    let view_key = key.clone();
    let shown_title = title.clone();
    let opened = cx.open_window_sync(
        WindowOptions {
            window_min_size: Some(size(px(min_width.into()), px(min_height.into()))),
            ..show.options((display_id, bounds))
        },
        move |window, cx| {
            if show == FirstShow::Cloaked {
                offscreen::show_cloaked(window, POPOUT_SIZE);
            }
            show.begin(window);
            window.set_window_title(&title);
            if let Some(focus) = &focus {
                focus.focus(window, cx);
            }
            cx.new(|cx| PopoutView::new(view_root, view_key, window, cx))
        },
    );
    let popout = opened.as_ref().ok().map(|handle| (*handle).into());
    window_order::place_behind_once_open(popout, behind, cx);
    let recorded = root.update(cx, |root, cx| match opened {
        Ok(handle) => {
            let popout = PopoutWindow {
                handle,
                title: shown_title,
            };
            root.popout_windows.insert(key, popout);
            // A popped tab's panes follow their focus in their new window.
            root.follow_pane_focus_windows(cx);
        }
        Err(err) => {
            tracing::error!(?key, "opening a pop-out window: {err:#}");
            root.forget_popout(&key, SavedRemoval::AtOnce, cx);
        }
    });
    if let Err(err) = recorded {
        tracing::debug!("a pop-out opened after the root view went: {err:#}");
    }
}

/// Closes `key`'s pop-out window once the current update is over; one already
/// gone is logged.
fn close_popout_window(key: &PopoutKey, handle: WindowHandle<PopoutView>, cx: &mut App) {
    let key = key.clone();
    cx.defer(move |cx| {
        if let Err(err) = handle.update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!(?key, "the pop-out window was already closed: {err:#}");
        }
    });
}

/// Points `handle`'s pop-out view at `key` once the current update is over; a
/// window gone by then is logged.
fn follow_popout_window(key: PopoutKey, handle: WindowHandle<PopoutView>, cx: &mut App) {
    cx.defer(move |cx| {
        let shown = key.clone();
        let followed = handle.update(cx, |view, _, cx| {
            view.follow(shown);
            cx.notify();
        });
        if let Err(err) = followed {
            tracing::debug!(?key, "a pop-out window to follow has gone: {err:#}");
        }
    });
}

/// Text size of the footer, flyout and overlay.
const UI_TEXT_SIZE: f32 = 12.0;
/// How far a divider press must travel before it resizes the split; anything
/// shorter is a click on the handle and sends nothing.
const DIVIDER_DRAG_THRESHOLD: f32 = 3.0;
/// The footer's height in logical pixels: a fixed strip at the window's edge.
pub const FOOTER_HEIGHT: f32 = 28.0;
/// Text size of the footer's counts and status text.
const FOOTER_TEXT_SIZE: f32 = 11.5;
/// The footer's daemon pill: its height and text size; it fits inside the fixed footer strip.
const FOOTER_PILL_HEIGHT: f32 = 20.0;
const FOOTER_PILL_TEXT_SIZE: f32 = 11.0;
/// Space between the footer's pill and its counts, and between two counts.
const FOOTER_GAP: f32 = 14.0;
pub use activity_bar::{ITEM_HEIGHT as RAIL_ITEM_HEIGHT, RAIL_WIDTH};

/// What a press on a drag handle is resizing.
enum Drag {
    Sidebar,
    /// A split of `tab_id`; `ratio` is where the drag has taken it so far.
    Divider {
        /// The window whose grid the press landed in; the drag follows only
        /// that window's pointer.
        window: WindowId,
        tab_id: String,
        split_path: Vec<u8>,
        /// Where the press landed; a press that stays within
        /// [`DIVIDER_DRAG_THRESHOLD`] of it is a click, not a resize.
        origin: (f32, f32),
        ratio: Option<f32>,
    },
    /// The source-control split between the changes and the History.
    ScSplit,
    /// The split between a section's commit list and its detail pane, by
    /// section key id.
    HistoryList(String),
    /// The Plan tab's docked issue detail.
    PlanDetail,
}

impl Drag {
    /// The window the press that started this drag landed in: a divider's
    /// own, and `main` for the handles only the main window draws.
    fn window(&self, main: WindowId) -> WindowId {
        match self {
            Self::Divider { window, .. } => *window,
            Self::Sidebar | Self::ScSplit | Self::HistoryList(_) | Self::PlanDetail => main,
        }
    }
}

/// The window's content: sidebar, tabs and panes, footer and overlays.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the flags belong to unrelated features (the sessions list loaded, the flyout, \
              the source-control picker, a drag-ending Esc), not to one state an enum could hold"
)]
pub struct RootView {
    /// The open connections, one per host: each one's command sender, its
    /// state machine as its network thread last reported it, and the
    /// daemon's handshake.
    hosts: Hosts,
    /// Opens a host's connection: the boot target's at construction, and
    /// each host [`Self::connect_host`] adds after.
    open_host: Transport,
    /// Which client this root serves.
    shape: RootShape,
    /// The terminals' clock.
    now: Clock,
    /// Repos, workspaces and every session the daemon knows, plus the
    /// sidebar layout.
    sidebar: SidebarModel,
    /// The tab list, the active tab and each tab's focused pane.
    tabs: TabsModel,
    /// A terminal for every pane of every tab, by pane id.
    panes: HashMap<String, PaneSlot>,
    /// What each pane shows, terminal or chat, and the chats loaded for them.
    chat: chat_view::ChatPanes,
    /// Scrollback retries already sent, so each goes out once per session.
    retries: RetryGate,
    /// Where each window's split tree was last laid out; a divider drag maps
    /// the pointer through its own window's.
    layouts: WindowLayouts,
    /// The window each menu, dialog and toast draws in, and the window the
    /// user last pressed a mouse button or a key in.
    overlays: OverlayOwners,
    /// Where each window's pointer last was, for the focus that follows it.
    last_pointer: pointer_focus::LastPointer,
    /// The tab whose name is being edited.
    renaming: Option<Rename>,
    /// Where the sidebar layout is saved; `None` when the config dir could
    /// not be resolved.
    ui_dir: Option<PathBuf>,
    /// The folder the user's themes live in; `None` when the config dir
    /// could not be resolved.
    themes_dir: Option<PathBuf>,
    drag: Option<Drag>,
    /// The pane of the shown tab a drag-and-drop gesture is over, and the
    /// edge of it a drop there takes, while the drop would be accepted.
    pane_drop: Option<(String, PaneDropEdge)>,
    /// The pane a header drag picked up, set when gpui starts the drag. It
    /// tells a pane drag from any other gpui drag (files dragged in from
    /// the OS), and counts only while gpui still has a drag under way.
    pane_drag: Option<DragPayload>,
    /// The session the dragged pane showed when the drag started, `None` for
    /// an empty pane: a pane that turns into another session, or loses this
    /// one, ends the drag.
    pane_drag_session: Option<String>,
    /// The pane header's own tooltips: the hovered header element, since
    /// when, and whether its tip shows below the header row.
    header_tips: header_tip::HeaderTips,
    /// Wakes the view when the hovered header element's tip is due.
    header_tip_timer: Option<Task<()>>,
    /// The pill a pill drag is over and the side of it the dragged pill
    /// lands on, while a drop there would change the strip's order.
    tab_drop: Option<(String, Side)>,
    /// The tab whose pill a drag picked up, set when gpui starts the drag;
    /// it counts only while gpui still has a drag under way.
    tab_drag: Option<String>,
    /// The sidebar container or leaf a row drag picked up, set when gpui
    /// starts the drag; it counts only while gpui still has a drag under
    /// way. A tab container's drag is a pill drag and sets `tab_drag`.
    sidebar_drag: Option<DragPayload>,
    /// The sidebar row a container, tab or leaf drag is over and the side
    /// of it the dragged row lands on, while a drop there would change the
    /// order; apart from `tab_drop`, which only pills draw.
    sidebar_drop: Option<(SidebarRow, Side)>,
    /// Whether the key press under way is an Esc that ended a drag; the
    /// root's key capture then drops it so nothing below sees it.
    escape_ended_drag: bool,
    /// The window's keystroke interceptor, which lets Esc end a drag before
    /// gpui dispatches the key to any keymap action.
    _drag_escape: gpui::Subscription,
    /// The open pop-out windows' contents, in the order they opened.
    popouts: Popouts,
    /// Each open pop-out's window.
    popout_windows: HashMap<PopoutKey, PopoutWindow>,
    /// The popped pane whose terminal has its pop-out window's keyboard.
    popout_focused: Option<String>,
    /// The session whose terminal the phone's Terminal page shows, in its pop-out slot.
    phone_terminal: Option<SessionRef>,
    /// How far this launch's reopening of the pop-outs saved at the last
    /// quit has come.
    popout_restore: PopoutRestore,
    /// The saved pop-outs of remote hosts' sessions the launch's restore
    /// left for their host's session list, in saved order.
    popouts_awaiting_hosts: Vec<ReturningPopout>,
    /// The pop-outs an update's restart reopens minimized, by the keys they
    /// were saved with, until the restore takes them.
    popouts_to_minimize: Vec<PopoutKey>,
    /// Asks whether a window is minimized.
    is_minimized: MinimizedQuery,
    /// The remote hosts whose session list has arrived this launch.
    remote_lists_in: HashSet<HostKey>,
    /// The hosts that have sent their session list since their latest
    /// `Welcome`, on a connection still open.
    lists_since_welcome: HashSet<HostKey>,
    /// The hosts that have sent their session list since the phone app last
    /// came to the foreground ([`Self::returned_to_foreground`]); the
    /// phone's notification sweep reads a host as loaded only then.
    lists_since_foreground: HashSet<HostKey>,
    /// The forgets of remote hosts' panes sent to This PC, and those
    /// waiting for it.
    pane_forgets: PaneForgets,
    /// Each host whose connection was dropped because another host's, of
    /// lower rank, reaches the same daemon, with that other host.
    duplicate_of: HashMap<HostKey, HostKey>,
    /// The daemon id each host named this launch, kept after its connection
    /// closes; only Forget clears a host's.
    daemon_of: HashMap<HostKey, String>,
    /// Each host forgotten in Connections whose panes move to another host,
    /// with that host, kept while a pane still names it.
    forgotten_rehost: HashMap<HostKey, HostKey>,
    /// Whether moving a window records its place for the next launch: only
    /// real, visible windows do, since gpui's test windows panic when asked
    /// for their handle and a cloaked window's place means nothing.
    remembers_window_places: bool,
    /// The main window's own focus, on its outermost element: a pane popping
    /// out hands the keyboard here when its terminal had it, so the app's
    /// shortcuts keep working with no terminal focused.
    root_focus: FocusHandle,
    /// Focus for the sidebar, which takes it on a click so Ctrl+B there
    /// toggles the sidebar instead of reaching the terminal.
    sidebar_focus: FocusHandle,
    /// The container row the sidebar's keyboard acts on, when any.
    row_focus: Option<String>,
    /// The repo or workspace a jump selected in the sidebar: the next
    /// toolbar New Session opens on it.
    preselected_target: Option<Target>,
    /// The sidebar body's scroll, which a jump moves to its row.
    sidebar_scroll: gpui::ScrollHandle,
    /// The container row a jump revealed, scrolled into view once the
    /// sidebar has laid it out.
    sidebar_reveal: Option<String>,
    /// The tabs and panes that took focus, most recent first, for the jump
    /// palette's order.
    focus_history: quick_jump::FocusHistory,
    /// The jump palette while it is open.
    quick_jump: Option<quick_jump_view::QuickJumpState>,
    /// Where the focused container row was last painted, by its key: a
    /// key that opens its menu anchors it there.
    focused_row_bounds: Option<(String, Bounds<Pixels>)>,
    /// The container row the pointer is over, while it is over one.
    hovered_container: Option<String>,
    /// The rail button whose tooltip a press put away.
    rail_tip: activity_bar::RailTipSuppression,
    /// Whether the pointer is in the window, in place of the platform's
    /// answer; `None` asks the platform.
    window_hover_override: Option<bool>,
    /// The launch-last replay waiting for the daemon's fresh branch name,
    /// if any.
    launch_last: launch_last::State,
    /// The session named on the command line or by a press on its toast, and
    /// the host that lists it: focused once the tabs and that host's
    /// sessions have arrived.
    wanted_session: Option<(HostKey, String)>,
    /// The daemon has sent its session list.
    sessions_loaded: bool,
    /// Why a request could not be carried out.
    status: String,
    /// Whether the daemon troubleshooting flyout is open.
    flyout_open: bool,
    /// The flyout's two-click stop.
    stop: StopConfirm,
    /// Whether the footer's accounts popover is open; it and the flyout
    /// never show together, and everything that closes one closes both.
    accounts_open: bool,
    /// Each host's saved accounts and the asks in flight, as the accounts
    /// chip and popover read them.
    accounts: accounts::AccountsState,
    /// The latest CPU and RAM sample of each tracked host, from its
    /// `Welcome` or the window's untrack or close until its next push.
    perf: perf_pills::PerfSamples,
    /// Where the CPU and RAM pills' right-click menu opened, while it shows.
    perf_menu: Option<Point<Pixels>>,
    /// The last copy, while its "copied" chip is up.
    copy_chip: Copied,
    /// Wakes the view when the chip's time is up.
    chip_timer: Option<Task<()>>,
    /// The flyout's files, or why the config dir could not be resolved.
    paths: Result<LogPaths, String>,
    /// The session context menu, while open.
    menu: Option<SessionMenu>,
    /// The gutter-dot command menu, while open.
    shell_menu: Option<ShellMenu>,
    /// The phone's sheet for a gutter dot's command, while up.
    phone_shell_sheet: Option<ShellSheet>,
    /// The menu a Ctrl+Shift+click or a Ctrl+right-click on a path link
    /// opened, while open.
    link_menu: Option<LinkMenu>,
    /// The open menu's keyboard focus, so Esc reaches it.
    menu_focus: FocusHandle,
    /// The repo or workspace context menu, while open.
    container_menu: Option<ContainerMenu>,
    /// A dispatch run leaf's context menu, while open.
    dispatch_menu: Option<crate::dispatch_menu::DispatchMenu>,
    /// The sessions toolbar's ⋯ menu.
    more_menu: sidebar_view::MoreMenu,
    /// A sidebar host header's right-click menu, while open.
    host_menu: Option<sidebar_view::HostMenu>,
    /// The appearance editor, or the Settings modal holding it at the app
    /// level, while open.
    appearance_editor: Option<AppearanceEditor>,
    /// The editor's keyboard focus when none of its fields holds it.
    appearance_focus: FocusHandle,
    /// The Settings modal's shown tab.
    settings_tab: settings_view::SettingsTab,
    /// The Settings tab list's keyboard focus, where Up and Down move.
    settings_tabs_focus: FocusHandle,
    /// The Settings content's scroll position and scrollbar.
    settings_scroll: scrollbar::Scrollbar,
    /// The Settings control Tab or a click last moved to; it has the
    /// keyboard while the modal's own focus does.
    settings_control: Option<settings_view::SettingsControl>,
    /// The Settings control the keyboard ring last had focused, as the
    /// last render saw it; when it leaves the ring the keyboard moves on
    /// from its place.
    settings_ring_control: Option<settings_view::SettingsControl>,
    /// The Settings search box, while Settings is open; built afresh at
    /// each opening.
    settings_search: Option<settings_view::SettingsSearch>,
    /// The Remote access page's port field and login launch, once shown.
    remote_access_tab: Option<settings_view::RemoteAccessTab>,
    /// The agent pages' launch-command and text fields, each kept per host
    /// and agent once its page was shown, while Settings is open.
    agent_tabs: settings_view::AgentTabs,
    /// Settings' toggles and choices waiting for Apply, and what OK waits
    /// for.
    settings_pending: settings_view::PendingSettings,
    /// The look `native-ui.json` keeps while Settings is open and previews
    /// the one drawn: every save writes it in place of the live six fields,
    /// OK and Apply move it to the live look, and closing Settings draws it
    /// again. `None` while Settings is closed.
    appearance_saved: Option<sidebar::SavedAppearance>,
    /// The host whose agent pages Settings shows: This PC each time
    /// Settings opens, and again once the shown host's connection closes.
    settings_host: HostKey,
    /// Reads and switches whether this PC starts the daemon at login.
    autostart: Arc<dyn remote_access::Autostart>,
    /// The title last set on the window.
    window_title: String,
    /// The title waiting out its debounce, if it differs from the one set.
    title_pending: Option<String>,
    /// Sets the pending title once its debounce is up.
    title_timer: Option<Task<()>>,
    /// Puts the count on the main window's taskbar button.
    taskbar_badge: Rc<dyn TaskbarBadge>,
    /// The badge last put on the taskbar button; `None` while it shows none.
    badge_shown: Option<BadgeOverlay>,
    /// Whether the button may not show `badge_shown`: a set failed, or the
    /// OS made the button afresh.
    badge_unsure: bool,
    /// The badge waiting out its debounce.
    badge_pending: Option<BadgeOverlay>,
    /// Sets the wanted badge once its debounce is up.
    badge_timer: Option<Task<()>>,
    /// Each repo's or workspace's last appearance sent, until the daemon's
    /// list echoes it: the daemon answers with the whole list and no
    /// request id, so the next change builds on this, not on what is
    /// stored.
    container_sends: HashMap<appearance_view::Level, AppearanceOverrides>,
    /// The tab context menu, while open.
    tab_menu: Option<TabMenu>,
    /// The open tab menu's keyboard focus, so Esc reaches it.
    tab_menu_focus: FocusHandle,
    /// The tab-close dialog, which asks whether a tab's live sessions keep
    /// running or stop, while open.
    tab_close: Option<tab_close::TabClose>,
    /// The open tab-close dialog's keyboard focus.
    tab_close_dialog_focus: FocusHandle,
    /// The pane-close and Move panes dialogs and the empty pane's menu.
    pane_ui: pane_menu::PaneUi,
    /// Each session's appearance changes the client sent and the daemon has
    /// not answered, keyed by request. Every send starts from the stored
    /// appearance with these over it, so a held key steps from where its
    /// last press left off and one change does not undo another still on
    /// its way.
    pending_appearance: appearance::InFlightAppearance,
    /// The sessions each host's connection has had a snapshot of. A
    /// status the sidebar kept from before a reconnect says nothing about
    /// an exit.
    seen_sessions: HashMap<HostKey, HashSet<String>>,
    /// Each host's last Linear context, which its panes read issue links
    /// against; written only by [`Self::on_linear_message`].
    linear_contexts: HashMap<HostKey, links::IssueContext>,
    /// Each host's Linear issues, key flag and requests in flight, which
    /// the hover card reads; written by [`Self::on_linear_message`] and
    /// [`Self::ask_linear_issue`].
    linear_issues: linear_card::LinearCache,
    /// The Linear card a pane shows: at most one at a time.
    linear_card: Option<linear_card::CardAnchor>,
    /// The touch dragging the phone's card sheet, while one is down.
    phone_card_drag: linear_card_view::SheetDrag,
    /// The panes the last frame drew; one that leaves it forgets its hover.
    drawn_panes: HashSet<String>,
    /// When the pending layout save is due, if one is.
    ui_save_deadline: Option<Instant>,
    /// Wakes the view when the layout save is due.
    ui_save_timer: Option<Task<()>>,
    /// Wakes the view when a resize's automatic grid re-pick is due.
    auto_grid_timer: Option<Task<()>>,
    /// Whether the owner is at the desk, as last reported to the hosts.
    presence: presence::PresenceReport,
    /// Re-reads [`Self::presence`] every [`presence::RECHECK_EVERY`].
    presence_timer: Option<Task<()>>,
    /// A header Stop waiting for its second click.
    confirm: HeaderStopConfirm,
    /// The last snapshot of each dispatch run a pane follows.
    kept_runs: dispatch_view::KeptRuns,
    /// The dispatch run, by host and run id, whose pane header Stop waits
    /// for its second click.
    run_stop_armed: Option<(HostKey, String)>,
    /// The log scroll of each pane that follows a dispatch run or a
    /// subagent, by pane id.
    run_scrolls: HashMap<String, dispatch_view::RunScroll>,
    /// The transcript held of each followed dispatch run or subagent, by
    /// host and key.
    transcripts: HashMap<(HostKey, transcript_view::TranscriptKey), transcript_view::Transcript>,
    /// Each transcript, by host and key, its host was asked to follow, with
    /// the request id of a follow not yet answered.
    transcript_follows: HashMap<(HostKey, transcript_view::TranscriptKey), Option<String>>,
    /// Each followed subagent whose follow its host refused while nothing
    /// was held of it, until a transcript of it comes or no pane follows it.
    transcripts_unavailable: HashSet<(HostKey, transcript_view::TranscriptKey)>,
    /// The last snapshot of each subagent a pane follows.
    kept_subagents: subagent_view::KeptSubagents,
    /// The Detached banner's Stop all waiting for its second click.
    detached_stop_all: sidebar_view::DetachedStopAll,
    /// Restarts and resumes waiting for their duplicate.
    duplicates: Duplicates,
    /// A Shift-duplicate waiting for its source's spawn config.
    prefills: Prefills,
    /// The delete-worktree confirm, while open.
    delete_dialog: Option<DeleteDialog>,
    /// The confirm's keyboard focus, so Esc, Enter and Tab reach it.
    dialog_focus: FocusHandle,
    /// The repo/workspace Remove flow: the armed container-menu row and the
    /// dialog that lists its live sessions.
    repo_remove: RepoRemove,
    /// The Remove dialog's keyboard focus, so Esc, Enter and Tab reach it.
    repo_remove_focus: FocusHandle,
    /// The workspace creator, while open: its mode, name, ticks, parse and
    /// wait for the daemon, beside the name field's input entity.
    workspace_creator: Option<WorkspaceCreatorDialog>,
    /// The creator's keyboard focus when its name field has it not.
    workspace_creator_focus: FocusHandle,
    /// The VS Code workspace suggestions the daemon pushed, shown one at a
    /// time.
    vscode_suggestions: VscodeSuggestions,
    /// The prompt's keyboard focus, so Esc, Enter and Tab reach it.
    vscode_prompt_focus: FocusHandle,
    /// The `.code-workspace` scan answers for the DIR and SH container
    /// folders, keyed by host and normalized path; `None` until the answer
    /// arrives.
    cwd_workspace_scans: HashMap<(HostKey, String), Option<VscodeWorkspaceSuggestion>>,
    /// The toasts, the action-failed notice and the checkout prompt.
    notices: Notices,
    /// Wakes the view when the next toast's time is up.
    toast_timer: Option<Task<()>>,
    /// The update This PC's daemon counts down to, while its toast shows.
    host_update: Option<host_update::HostUpdateCountdown>,
    /// The last update the daemon cancelled or launched; a repeat of its
    /// countdown notice is ignored.
    host_update_ended: Option<String>,
    /// Wakes the view when the countdown's next second is up; the one timer
    /// the update on screen ticks with.
    host_update_timer: Option<Task<()>>,
    /// This app's own update, while a host's request drives it: the
    /// countdown, its toast and the check that follows it.
    client_update: Option<update_view::ClientUpdate>,
    /// The remote hosts' updates this client asked for, while pending.
    remote_updates: remote_update::RemoteUpdates,
    /// The Update host confirm dialog, while open.
    host_update_dialog: Option<host_update_dialog::HostUpdateDialog>,
    /// Checks the pending remote updates' bounds every second while any is
    /// pending.
    remote_update_timer: Option<Task<()>>,
    /// The modal notices' keyboard focus.
    notice_focus: FocusHandle,
    /// What a close or a move can be taken back with, newest first.
    undo: UndoShelf,
    /// Wakes the view when the next undo entry's time is up.
    undo_timer: Option<Task<()>>,
    /// Spawns waiting for the daemon's reply.
    spawns: PendingSpawns,
    /// The spawn dialog, while open: its form, or its no-repos state.
    spawn_dialog: Option<SpawnModal>,
    /// The spawn dialog's keyboard focus when no text field of it holds it.
    spawn_focus: FocusHandle,
    /// The Shell… dialog, while open.
    shell_dialog: Option<ShellDialog>,
    /// The Shell… dialog's keyboard focus when its folder field has it not.
    shell_focus: FocusHandle,
    /// Numbers the Shell… dialogs, so a folder picker's answer reaches only
    /// the dialog that asked for it.
    shell_generation: u64,
    /// The Fetch file… dialog, while open.
    fetch_dialog: Option<FetchDialog>,
    /// The Fetch file… dialog's keyboard focus when its path field has it
    /// not.
    fetch_focus: FocusHandle,
    /// The Connections picker, while open.
    connection_picker: Option<ConnectionPickerDialog>,
    /// The Connections picker's keyboard focus when its fields have it not.
    connection_picker_focus: FocusHandle,
    /// The Themes modal, over Settings.
    themes_modal: Option<ThemesModal>,
    themes_focus: FocusHandle,
    /// The Tailscale the Connections picker scans for peers.
    peer_source: Arc<dyn PeerSource + Send + Sync>,
    /// Where the Connections picker's Test connection runs `ssh`.
    ssh_tester: Arc<dyn SshTester + Send + Sync>,
    /// The Add repo prompt on a remote host, while open.
    host_path_prompt: Option<HostPathDialog>,
    /// The Add repo prompt's keyboard focus when its path field has it not.
    host_path_focus: FocusHandle,
    /// The What's new window, while open.
    whats_new: Option<WhatsNew>,
    whats_new_focus: FocusHandle,
    /// The What's new body's scrollbar, reset each time the window opens.
    whats_new_scroll: scrollbar::Scrollbar,
    /// Quick-shell folders waiting for the spawn they came with to land.
    quick_shell_saves: PendingQuickShell,
    /// Branch names the daemon suggested, per repo or workspace.
    branch_cache: BranchCache,
    /// Quits the app, once.
    quitter: Quitter,
    /// The exit dialog, while open.
    exit: Option<ExitView>,
    /// The exit dialog's keyboard focus.
    quit_focus: FocusHandle,
    /// The first-connect layout chooser, while open.
    layout_chooser: Option<layout_chooser::LayoutChooser>,
    /// The layout chooser's keyboard focus.
    chooser_focus: FocusHandle,
    /// The host rebind dialog, while open.
    host_rebind: Option<host_rebind_view::HostRebindDialog>,
    /// The host rebind dialog's keyboard focus.
    host_rebind_focus: FocusHandle,
    /// The arrangement the chooser picked, applied to the daemon's next tab
    /// list.
    pending_arrangement: Option<layout_chooser::Arrangement>,
    /// Worktree cleanups that failed, one per session; the head is shown.
    cleanup_failed: cleanup_failed::CleanupQueue,
    /// The cleanup-failed dialog's keyboard focus.
    cleanup_focus: FocusHandle,
    /// The mode a safe start still has to act on, until This PC's first tab
    /// list or layout question comes.
    pending_safe_start: start_guard::StartMode,
    /// The prompt a start after a crashed one raised, and the tab list it
    /// holds undrawn, until the user chooses.
    start_notice: Option<start_guard_view::HeldStart>,
    start_notice_focus: FocusHandle,
    stable_timer_started: bool,
    /// The tabs a safe start closed, until the daemon has no record of them.
    closed_by_safe_start: start_guard::ClosedTabs,
    /// Opens the terminals' links, on background threads.
    opener: Arc<dyn Opener>,
    /// The OS notifications attention events fire.
    notifications: notify::Notifications,
    /// The confirm open before a link runs a file that runs code.
    run_confirm: Option<RunConfirm>,
    /// The run confirm's keyboard focus.
    run_focus: FocusHandle,
    /// The source-control statuses and the requests out for them.
    sc: ScModel,
    /// The host whose source-control models (`sc`, `history`,
    /// `changes.writes` and `stash.model`) are the live ones.
    sc_shown: HostKey,
    /// Every other host's source-control models, parked until it shows.
    sc_parked: HashMap<HostKey, source_control_view::ScModels>,
    /// Whether the source-control repo picker's menu is open.
    sc_picker_open: bool,
    /// The source-control History: commits, details and remotes.
    history: history::HistoryModel,
    /// Where the source-control body and History blocks were last laid
    /// out; the split drags map the pointer through it.
    sc_layout: history::ScLayout,
    /// The source-control writes out, the banners failed ones left, the
    /// file menu and the discard confirm.
    changes: ChangesUi,
    /// The stash lists, the stash writes out, the push inputs and the drop
    /// confirm.
    stash: StashUi,
    /// A view for every diff tab, by tab id.
    diff_tabs: HashMap<String, diff_tab_view::DiffSlot>,
    /// The diff requests' ids, and the tab an open waits to activate.
    diff_opens: diff_tab::DiffOpens,
    /// The state of every viewer tab, by tab id.
    viewer_tabs: HashMap<String, viewer_tab::ViewerTab>,
    /// Each viewer tab's header bounds at the last frame, by tab id: what
    /// its fit is judged on.
    viewer_headers: HashMap<String, gpui::Bounds<Pixels>>,
    /// The open ⋯ menu of a narrow viewer header.
    viewer_menu: Option<viewer_menu::ViewerMenu>,
    /// The viewer opens out, and the tab one waits to activate.
    viewer_opens: viewer_tab::ViewerOpens,
    /// The follow tab opens out, and the tab one waits to activate.
    follow_opens: tab_opens::TabOpens,
    /// Each follow tab's scroll, by tab id, while the tab is in the layout.
    follow_scrolls: HashMap<String, gpui::ScrollHandle>,
    /// The gate logs the gate log tabs read as views, and each such tab's
    /// part of the window.
    gate_logs: gate_log::GateLogs,
    gate_log_tabs_ui: gate_log_view::GateLogTabs,
    /// The keyboard of the viewer tab shown.
    viewer_focus: FocusHandle,
    /// The keyboard of the gate log tab a window shows.
    gate_log_focus: FocusHandle,
    /// The Dashboard opens out, and the tab one waits to activate.
    dashboard_opens: tab_opens::TabOpens,
    /// The `AnswerPrompt`s the Dashboard's ask blocks sent.
    dashboard_answers: dashboard_tab::DashboardAnswers,
    /// The drawers open under By status rows.
    dashboard_drawers: dashboard_tab::DashboardDrawers,
    /// The last `WatchDashboard` sent on this connection: whether the
    /// daemon is streaming the Dashboard's facts to this client.
    dashboard_watch: HashSet<HostKey>,
    /// The Dashboard's facts, as the daemon last streamed them.
    dashboard_facts: dashboard_facts::HostFacts,
    dashboard_tracks: dashboard_facts::HostTracks,
    /// The Dashboard body's scroll, which a queue chip or a lane row moves
    /// to its row.
    dashboard_scroll: gpui::ScrollHandle,
    /// The session whose By status row the body scrolls to the top once it
    /// has been laid out; `scroll_probe` takes it.
    dashboard_scroll_to: Option<String>,
    /// Repaints the Dashboard while its tab is active, so the ages count.
    dashboard_timer: Option<Task<()>>,
    /// The width of the room under the Dashboard's strips as last laid out;
    /// `None` before the first layout.
    dashboard_width: Option<f32>,
    /// That room's height, which sets the Compact view's capacity.
    dashboard_height: Option<f32>,
    /// The keyboard stop of the Dashboard's view toggle.
    dashboard_toggle_focus: FocusHandle,
    /// Whether the By repo lanes show a faded lane for each container with
    /// no listed session; not saved.
    dashboard_lanes_all: bool,
    /// The tab active after the last tab change, so a diff or viewer tab
    /// takes the keyboard when it becomes active.
    last_active_tab: Option<String>,
    /// The session a terminal tab focused last, so the source-control
    /// panel keeps its sections while a diff tab is active.
    last_focused_session: Option<String>,
    /// Asks for a folder.
    pick_folder: FolderPicker,
    /// Asks for a file: a `.code-workspace` for the workspace creator, a
    /// prompts or variable file for the preset wizard.
    pick_file: FilePicker,
    /// Asks where to save a file: an exported theme.
    pick_save: SavePicker,
    /// The preset wizard, while open.
    preset_wizard: Option<preset_wizard_view::PresetWizardDialog>,
    /// The preset wizard's keyboard focus.
    preset_wizard_focus: FocusHandle,
    /// The preset launch jobs this window started, which outlive the wizard.
    preset_launches: preset_launch::PresetLaunches,
    /// The sessions a launch toast's Select marked in the sidebar, until a
    /// session click or a new connection; in memory only.
    launched_highlight: preset_launch::LaunchHighlight,
    /// How many times the launch toasts' buttons were refitted; specs read
    /// it to see a terminal frame skip that upkeep.
    preset_launch_syncs: u64,
    /// The Settings Worktrees tab's path field and its save in flight, per
    /// host the selector has shown it for while Settings is open.
    worktrees_tabs: HashMap<HostKey, settings_view::WorktreesTab>,
    /// Each host's Dashboard summarizer status, its Test and its refused
    /// cap, as the Settings Dashboard tab reads them.
    summarizer_settings: summarizer_settings::SummarizerSettingsState,
    /// Each host's Linear status, its Test and its refused key, as the
    /// Settings Linear tab reads them; its switch also turns the host's
    /// issue links off.
    linear_settings: linear_settings::LinearSettingsState,
    /// The Settings Dashboard tab's key, variable and cap fields, kept per
    /// host once its tab was shown, while Settings is open.
    dashboard_settings_tabs: HashMap<HostKey, settings_view::DashboardSettingsTab>,
    /// The Manage worktrees modal, while open.
    worktrees_manager: Option<worktrees_manager::WorktreesManager>,
    /// The Manage worktrees modal's keyboard focus.
    worktrees_focus: FocusHandle,
    /// The ended sessions each host's daemon keeps, which the Recover
    /// dialog lists.
    session_history: recover::HostHistories,
    /// The Recover dialog, while open.
    recover: Option<recover::RecoverDialog>,
    /// The Recover dialog's keyboard focus.
    recover_focus: FocusHandle,
    /// The devices waiting for remote access and the approval dialog.
    pairing: pairing_view::PairingView,
    /// The approved devices and the block confirm.
    devices: devices_view::DevicesView,
    /// This PC's own pairing with a tailnet host that does not know it.
    device_pairing: device_pairing_view::DevicePairingView,
    /// The phone's Notifications switch per saved tailnet host, as the
    /// daemons' `PushStatus` replies set it.
    push: phone::push::PushHosts,
    /// The replies to the requests the phone's sheet has out; empty on a
    /// desktop, which registers none.
    phone_replies: phone::sheet::PhoneReplies,
    /// The device tokens this PC holds per tailnet host.
    tokens: Arc<dyn DeviceTokenStore>,
    /// Ends the wait for a recovery that goes unanswered.
    recover_timer: Option<Task<()>>,
    /// The recoveries this window sent and has had no answer to, by request
    /// id, each with the host that recovers them and the requested sessions
    /// that were abandoned (the daemon hands those their old panes itself).
    recover_requests: HashMap<String, (HostKey, HashSet<String>)>,
    /// Recovered sessions to place, one batch per answer with the host that
    /// recovers them, waiting for every snapshot of their batch there.
    recover_batches: Vec<(HostKey, Vec<String>)>,
    /// Repaints the Needs You panel while it shows, so its waits count up.
    needs_you_timer: Option<Task<()>>,
    /// The redraw for times on screen that move by themselves.
    live_times: live_times::LiveTimer,
    /// How many times that timer has repainted the panel.
    needs_you_repaints: usize,
    /// Each host's gate state, gate history and stepper writes, and the
    /// Gates panel's row menu and timers.
    gates_ui: gates_view::GatesUi,
    /// Each host's costs requests and answers, the refresh timer and the
    /// Costs tab's switches.
    costs_ui: costs_view::CostsUi,
    /// The Costs tab opens out, and the tab one waits to activate.
    costs_opens: tab_opens::TabOpens,
    /// The Plan tab opens out, and the tab one waits to activate.
    plan_opens: tab_opens::TabOpens,
    /// The Plan board, the watch on it and the tab's repaint timer.
    plan_ui: plan_tab::PlanUi,
    /// The files being fetched from a remote host.
    fetches: file_fetch::FetchRegistry,
    /// The pasted images sent to a remote host, waiting for their path.
    uploads: paste_upload::PendingUploads,
    /// Where the open the run confirm asks about came from.
    run_confirm_origin: open_view::Origin,
    /// The folder fetched files are saved under, or why it could not be
    /// resolved.
    remote_files_root: Result<PathBuf, String>,
    /// The phone's saved file fetches, until the phone's root takes them.
    phone_fetched: Vec<PhoneFetched>,
    /// What paths tapped on the phone opened, until the phone's root takes
    /// them.
    phone_opens: Vec<PhoneOpen>,
    /// The stats the phone sent about its kept copies, and their answers.
    pub(crate) phone_stats: PhoneStats,
    /// The phone browser's host answers and each connection's host info.
    pub(crate) phone_browse: phone::browser::Inbox,
    /// Copies of the replies the phone's spawn form reads, until the phone
    /// takes them; kept only while [`Self::phone_spawn_listening`].
    phone_spawn_inbox: Vec<(HostKey, DaemonMessage)>,
    /// Whether the phone's spawn form is open and takes its replies.
    phone_spawn_listening: bool,
    /// The desktop's own layout on each host, which the phone's Desktop
    /// tabs order groups Home by.
    pub(crate) phone_layouts: phone::order::PhoneLayouts,
    /// The updater, the update ready to install and the last check.
    update: update_view::UpdateUi,
}

impl RootView {
    /// A view on the live daemon: the network thread, the config dir's
    /// layout and files, and the system clock.
    pub fn new(
        wanted_session: Option<String>,
        start_mode: start_guard::StartMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let LiveSeams {
            open_host,
            ui_dir,
            paths,
            tokens,
        } = live_seams(protocol::ClientKind::Native);
        let deps = RootDeps {
            open_host,
            ui_dir,
            paths,
            wanted: wanted_session,
            start_mode,
            now: Arc::new(Instant::now),
            quit: Box::new(|cx: &mut App| cx.quit()),
            open: crate::open::opener_for(offscreen::requested()),
            notify: if offscreen::requested() {
                Arc::new(SilentNotifier)
            } else {
                Arc::new(SystemNotifier)
            },
            toast_placer: Arc::new(SystemToastPlacer),
            sound: if offscreen::requested() {
                Arc::new(SilentSounder)
            } else {
                Arc::new(sound::SystemSounder::default())
            },
            badge: if offscreen::requested() {
                Rc::new(NoTaskbarBadge)
            } else {
                Rc::new(taskbar_badge::SystemTaskbarBadge::default())
            },
            pick_folder: if offscreen::requested() {
                folder_picker::offscreen_folder_picker()
            } else {
                folder_picker::system_folder_picker(window)
            },
            pick_file: if offscreen::requested() {
                folder_picker::offscreen_file_picker()
            } else {
                folder_picker::system_file_picker(window)
            },
            pick_save: if offscreen::requested() {
                folder_picker::offscreen_save_picker()
            } else {
                folder_picker::system_save_picker(window)
            },
            autostart: remote_access::autostart_for(offscreen::requested()),
            tokens,
            // The cloaked smoke window neither checks nor takes the last
            // update's result, which belongs to the user's own client.
            updater: Arc::new(update::SystemUpdater::new(
                daemon_client::updates_dir().map_err(|err| format!("{err:#}")),
                update::checks_allowed() && !offscreen::requested(),
            )),
            is_minimized: Rc::new(window_state::is_minimized),
            shape: RootShape::Desktop,
        };
        let mut root = Self::with_transport(deps, window, cx);
        // macOS draws no Dock badge until the app has asked for the badge
        // permission: ask once, and re-apply the count once it is granted.
        #[cfg(target_os = "macos")]
        RootView::request_badge_permission(window, cx);
        // A Dock badge outlives the process, so the app clears its own on the
        // way out instead of leaving it for the next launch.
        #[cfg(target_os = "macos")]
        RootView::clear_badge_on_quit(cx);
        // Presses the toast activator receives, those that arrived before
        // this window among them, go to this window's pairing actions.
        toast_activation::attach(&root.pairing_sink());
        // The cloaked window neither restores nor saves its place.
        root.remembers_window_places = !offscreen::requested();
        if root.remembers_window_places {
            cx.observe_window_bounds(window, |root, window, cx| {
                root.remember_window_place(window, cx);
            })
            .detach();
        }
        root
    }

    /// Follows the window's activation and bounds. Ctrl stays down in the
    /// window's record while another window has the keyboard, so leaving
    /// the window ends link mode; a resize moves every dot, so an open
    /// gutter menu closes with it rather than point at a row that is no
    /// longer there, and it also re-fits an automatic grid's columns.
    fn watch_window(window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_activation(window, |root, window, cx| {
            if window.is_window_active() {
                // The window gaining focus fits the sessions it shows to
                // its panes; before the first tab list, the panes that
                // list binds claim at their first measure.
                if !root.tabs.arm_focus_claim() {
                    root.claim_active_panes_for_focus(cx);
                }
                if let Some(id) = root.shown_session() {
                    // Coming back to the window shows its focused session:
                    // a turn that finished there while it was inactive is
                    // seen.
                    root.mark_session_seen(None, &id, cx);
                }
            } else {
                root.set_link_mode(false, window, cx);
                // A focus claim the window's panes, or its first tab list,
                // have not sent yet goes with the focus.
                root.tabs.clear_focus_claim();
                root.drop_active_panes_focus_claims(cx);
            }
            root.dismiss_skipped_toasts(window.is_window_active(), cx);
            root.report_presence(window, cx);
        })
        .detach();
        cx.observe_window_bounds(window, |root, window, cx| {
            root.mark_active_panes_resized(cx);
            root.close_shell_menu(window, cx);
            root.schedule_auto_grid_resend(window, cx);
        })
        .detach();
    }

    /// Records where the window now is and schedules a save, unless it is
    /// minimized, has no area, or has not moved.
    fn remember_window_place(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.ui_dir.is_none() {
            return;
        }
        let Some(state) = window_place(window, cx) else {
            return;
        };
        if self.sidebar.set_window_state(state) {
            self.schedule_ui_save(cx);
        }
    }

    /// Records where `key`'s pop-out window now is and schedules a save, as
    /// [`Self::remember_window_place`] does for the main window.
    pub(crate) fn remember_popout_place(
        &mut self,
        key: &PopoutKey,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.remembers_window_places || self.ui_dir.is_none() {
            return;
        }
        let Some(state) = window_place(window, cx) else {
            return;
        };
        if self.sidebar.set_popout_window(key, state) {
            self.schedule_ui_save(cx);
        }
    }

    /// A view over `deps`: it sends through `deps.tx` and handles every
    /// event `deps.events` delivers. A request to close the window goes
    /// through the quit flow.
    #[expect(
        clippy::too_many_lines,
        reason = "One line per RootView field, newest last: the list is the struct, \
                  and a split constructor would hide a field's default among helpers."
    )]
    pub fn with_transport(deps: RootDeps, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let RootDeps {
            open_host,
            ui_dir,
            paths,
            wanted,
            now,
            quit,
            open,
            notify,
            toast_placer,
            sound,
            badge,
            pick_folder,
            pick_file,
            pick_save,
            autostart,
            tokens,
            updater,
            start_mode,
            is_minimized,
            shape,
        } = deps;
        let quit = start_guard_view::stable_on_quit(quit, ui_dir.clone());
        Self::watch_window(window, cx);
        // A phone has no window to close.
        if shape == RootShape::Desktop {
            Self::watch_close_request(window, cx);
        }
        let mut ui = ui_dir
            .as_deref()
            .map_or_else(UiState::default, load_ui_state);
        start_guard::set_safe_start_pending(start_mode != start_guard::StartMode::Normal);
        if ui.general.detailed_logging {
            let outcome = crate::logging::set_detailed(true);
            crate::logging::log_outcome(outcome, true);
        }
        let hosts = Self::start_hosts(shape, &open_host, window, cx);
        let drag_escape = Self::intercept_drag_escape(window, cx);
        let themes_dir = ui_dir
            .as_deref()
            .map(|dir| dir.join(theme_store::THEMES_DIR));
        if let (Some(dir), Some(themes)) = (ui_dir.as_deref(), themes_dir.as_ref())
            && theme_store::migrate_app_colors(
                &mut ui,
                &theme_store::ThemeStore::new(themes.clone()),
            )
            && let Err(err) = save_ui_state(dir, &ui)
        {
            tracing::warn!("saving the layout after moving the app colours into a theme: {err:#}");
        }
        cx.set_global(mouse::CopyOnSelect(ui.general.copy_on_select));
        cx.set_global(mouse::ClickThrough(ui.general.click_through_inactive_pane));
        fonts::set_ui_family(ui.ui_font_family.as_deref(), cx);
        fonts::set_ui_text_size(ui.ui_text_size, cx);
        fonts::set_ui_weight(ui.ui_font_weight, cx);
        let theme = theme_store::resolve_selection(themes_dir.as_deref(), ui.theme.as_deref());
        ui_theme::set_theme(theme, cx);
        let chat = chat_view::ChatPanes::new();
        let mut view = Self {
            hosts,
            open_host,
            shape,
            now,
            tabs: TabsModel::new(ui.active_tab_id.clone()),
            sidebar: {
                let mut sidebar = SidebarModel::new(ui);
                sidebar.set_theme_base(appearance::ThemeBase::of(&theme));
                if shape == RootShape::Phone {
                    sidebar.hide_this_pc();
                }
                sidebar
            },
            panes: HashMap::new(),
            chat,
            retries: RetryGate::default(),
            layouts: WindowLayouts::new(window.window_handle().window_id()),
            overlays: OverlayOwners::new(window.window_handle().window_id()),
            renaming: None,
            ui_dir,
            themes_dir,
            drag: None,
            pane_drop: None,
            pane_drag: None,
            pane_drag_session: None,
            last_pointer: pointer_focus::LastPointer::default(),
            header_tips: header_tip::HeaderTips::default(),
            header_tip_timer: None,
            tab_drop: None,
            tab_drag: None,
            sidebar_drag: None,
            sidebar_drop: None,
            escape_ended_drag: false,
            _drag_escape: drag_escape,
            popouts: Popouts::default(),
            popout_windows: HashMap::new(),
            popout_focused: None,
            phone_terminal: None,
            popout_restore: PopoutRestore::Waiting,
            popouts_awaiting_hosts: Vec::new(),
            popouts_to_minimize: Vec::new(),
            is_minimized,
            remote_lists_in: HashSet::new(),
            lists_since_welcome: HashSet::new(),
            lists_since_foreground: HashSet::new(),
            pane_forgets: PaneForgets::default(),
            duplicate_of: HashMap::new(),
            daemon_of: HashMap::new(),
            forgotten_rehost: HashMap::new(),
            remembers_window_places: false,
            root_focus: cx.focus_handle(),
            sidebar_focus: cx.focus_handle(),
            row_focus: None,
            preselected_target: None,
            sidebar_scroll: gpui::ScrollHandle::new(),
            sidebar_reveal: None,
            focus_history: quick_jump::FocusHistory::default(),
            quick_jump: None,
            focused_row_bounds: None,
            hovered_container: None,
            rail_tip: activity_bar::RailTipSuppression::default(),
            window_hover_override: None,
            launch_last: launch_last::State::default(),
            wanted_session: wanted.map(|id| (HostKey::Local, id)),
            sessions_loaded: false,
            status: String::new(),
            flyout_open: false,
            stop: StopConfirm::default(),
            accounts_open: false,
            accounts: accounts::AccountsState::default(),
            perf: perf_pills::PerfSamples::default(),
            perf_menu: None,
            copy_chip: Copied::default(),
            chip_timer: None,
            paths,
            menu: None,
            shell_menu: None,
            phone_shell_sheet: None,
            link_menu: None,
            menu_focus: cx.focus_handle(),
            container_menu: None,
            dispatch_menu: None,
            more_menu: sidebar_view::MoreMenu::Closed,
            host_menu: None,
            appearance_editor: None,
            appearance_focus: cx.focus_handle(),
            settings_tab: settings_view::SettingsTab::default(),
            settings_tabs_focus: cx.focus_handle(),
            settings_scroll: scrollbar::Scrollbar::default(),
            settings_control: None,
            settings_ring_control: None,
            settings_search: None,
            remote_access_tab: None,
            agent_tabs: settings_view::AgentTabs::default(),
            settings_pending: settings_view::PendingSettings::default(),
            appearance_saved: None,
            settings_host: HostKey::Local,
            autostart,
            window_title: String::new(),
            title_pending: None,
            title_timer: None,
            taskbar_badge: badge,
            badge_shown: None,
            badge_unsure: taskbar_badge::starts_unsure(cfg!(target_os = "macos")),
            badge_pending: None,
            badge_timer: None,
            container_sends: HashMap::new(),
            tab_menu: None,
            tab_menu_focus: cx.focus_handle(),
            tab_close: None,
            tab_close_dialog_focus: cx.focus_handle(),
            pane_ui: pane_menu::PaneUi::new(cx.focus_handle(), cx.focus_handle()),
            pending_appearance: appearance::InFlightAppearance::default(),
            seen_sessions: HashMap::new(),
            linear_contexts: HashMap::new(),
            linear_issues: linear_card::LinearCache::default(),
            linear_card: None,
            phone_card_drag: linear_card_view::SheetDrag::default(),
            drawn_panes: HashSet::new(),
            ui_save_deadline: None,
            ui_save_timer: None,
            auto_grid_timer: None,
            presence: presence::PresenceReport::default(),
            presence_timer: None,
            confirm: HeaderStopConfirm::default(),
            kept_runs: dispatch_view::KeptRuns::default(),
            run_stop_armed: None,
            run_scrolls: HashMap::new(),
            transcripts: HashMap::new(),
            transcript_follows: HashMap::new(),
            transcripts_unavailable: HashSet::new(),
            kept_subagents: subagent_view::KeptSubagents::default(),
            detached_stop_all: sidebar_view::DetachedStopAll::default(),
            duplicates: Duplicates::default(),
            prefills: Prefills::default(),
            delete_dialog: None,
            dialog_focus: cx.focus_handle(),
            repo_remove: RepoRemove::default(),
            repo_remove_focus: cx.focus_handle(),
            notices: Notices::default(),
            toast_timer: None,
            host_update: None,
            host_update_ended: None,
            host_update_timer: None,
            client_update: None,
            remote_updates: remote_update::RemoteUpdates::default(),
            host_update_dialog: None,
            remote_update_timer: None,
            notice_focus: cx.focus_handle(),
            undo: UndoShelf::default(),
            undo_timer: None,
            spawns: PendingSpawns::default(),
            spawn_dialog: None,
            spawn_focus: cx.focus_handle(),
            shell_dialog: None,
            shell_focus: cx.focus_handle(),
            fetch_dialog: None,
            fetch_focus: cx.focus_handle(),
            connection_picker: None,
            connection_picker_focus: cx.focus_handle(),
            themes_modal: None,
            themes_focus: cx.focus_handle(),
            peer_source: Arc::new(SystemPeers),
            ssh_tester: Arc::new(SystemSsh),
            host_path_prompt: None,
            host_path_focus: cx.focus_handle(),
            whats_new: None,
            whats_new_focus: cx.focus_handle(),
            whats_new_scroll: scrollbar::Scrollbar::default(),
            shell_generation: 0,
            quick_shell_saves: PendingQuickShell::default(),
            branch_cache: BranchCache::default(),
            quitter: Quitter::new(quit),
            exit: None,
            quit_focus: cx.focus_handle(),
            layout_chooser: None,
            chooser_focus: cx.focus_handle(),
            host_rebind: None,
            host_rebind_focus: cx.focus_handle(),
            pending_arrangement: None,
            cleanup_failed: cleanup_failed::CleanupQueue::default(),
            cleanup_focus: cx.focus_handle(),
            pending_safe_start: start_mode,
            start_notice: None,
            start_notice_focus: cx.focus_handle(),
            stable_timer_started: false,
            closed_by_safe_start: start_guard::ClosedTabs::default(),
            opener: open,
            notifications: notify::Notifications::new(notify, toast_placer, sound),
            run_confirm: None,
            run_focus: cx.focus_handle(),
            sc: ScModel::default(),
            sc_shown: HostKey::Local,
            sc_parked: HashMap::new(),
            sc_picker_open: false,
            history: history::HistoryModel::default(),
            sc_layout: history::ScLayout::default(),
            changes: ChangesUi::new(cx.focus_handle()),
            stash: StashUi::new(cx.focus_handle()),
            diff_tabs: HashMap::new(),
            diff_opens: diff_tab::DiffOpens::default(),
            viewer_tabs: HashMap::new(),
            viewer_headers: HashMap::new(),
            viewer_menu: None,
            viewer_opens: viewer_tab::ViewerOpens::default(),
            follow_opens: tab_opens::TabOpens::new("follow-open"),
            follow_scrolls: HashMap::new(),
            gate_logs: gate_log::GateLogs::default(),
            gate_log_tabs_ui: HashMap::new(),
            viewer_focus: cx.focus_handle(),
            gate_log_focus: cx.focus_handle(),
            dashboard_opens: tab_opens::TabOpens::new("dashboard-open"),
            dashboard_answers: dashboard_tab::DashboardAnswers::default(),
            dashboard_drawers: dashboard_tab::DashboardDrawers::default(),
            dashboard_watch: HashSet::new(),
            dashboard_facts: dashboard_facts::HostFacts::default(),
            dashboard_tracks: dashboard_facts::HostTracks::default(),
            dashboard_scroll: gpui::ScrollHandle::new(),
            dashboard_scroll_to: None,
            dashboard_timer: None,
            dashboard_width: None,
            dashboard_height: None,
            dashboard_toggle_focus: cx.focus_handle(),
            dashboard_lanes_all: false,
            last_active_tab: None,
            last_focused_session: None,
            pick_folder,
            pick_file,
            pick_save,
            preset_wizard: None,
            preset_wizard_focus: cx.focus_handle(),
            preset_launches: preset_launch::PresetLaunches::default(),
            launched_highlight: preset_launch::LaunchHighlight::default(),
            preset_launch_syncs: 0,
            workspace_creator: None,
            workspace_creator_focus: cx.focus_handle(),
            vscode_suggestions: VscodeSuggestions::default(),
            vscode_prompt_focus: cx.focus_handle(),
            cwd_workspace_scans: HashMap::new(),
            worktrees_tabs: HashMap::new(),
            summarizer_settings: summarizer_settings::SummarizerSettingsState::default(),
            linear_settings: linear_settings::LinearSettingsState::default(),
            dashboard_settings_tabs: HashMap::new(),
            worktrees_manager: None,
            worktrees_focus: cx.focus_handle(),
            session_history: recover::HostHistories::default(),
            recover: None,
            recover_focus: cx.focus_handle(),
            pairing: pairing_view::PairingView::new(
                cx.focus_handle(),
                Self::forward_pairing_actions(window, cx),
            ),
            devices: devices_view::DevicesView::new(cx.focus_handle()),
            device_pairing: device_pairing_view::DevicePairingView::new(cx.focus_handle()),
            push: phone::push::PushHosts::default(),
            phone_replies: phone::sheet::PhoneReplies::default(),
            tokens,
            recover_timer: None,
            recover_requests: HashMap::new(),
            recover_batches: Vec::new(),
            needs_you_timer: None,
            live_times: live_times::LiveTimer::default(),
            needs_you_repaints: 0,
            gates_ui: gates_view::GatesUi::default(),
            costs_ui: costs_view::CostsUi::default(),
            costs_opens: tab_opens::TabOpens::new("costs-open"),
            plan_opens: tab_opens::TabOpens::new("plan-open"),
            plan_ui: plan_tab::PlanUi::default(),
            fetches: file_fetch::FetchRegistry::new(&format!(
                "{:x}",
                uuid::Uuid::new_v4().as_u64_pair().0
            )),
            uploads: paste_upload::PendingUploads::default(),
            run_confirm_origin: open_view::Origin::Link,
            remote_files_root: daemon_client::remote_files_dir()
                .map(file_fetch_view::absolute_root)
                .map_err(|err| format!("{err:#}")),
            phone_fetched: Vec::new(),
            phone_opens: Vec::new(),
            phone_stats: PhoneStats::default(),
            phone_browse: phone::browser::Inbox::default(),
            phone_spawn_inbox: Vec::new(),
            phone_spawn_listening: false,
            phone_layouts: phone::order::PhoneLayouts::default(),
            update: update_view::UpdateUi::new(updater),
        };
        view.arm_needs_you_repaint(cx);
        // A phone app does not update itself.
        if view.shape == RootShape::Desktop {
            view.start_update_checks(cx);
            // Nor does it report presence: no re-read timer either.
            view.watch_presence(window, cx);
        }
        view.connect_saved_hosts(window, cx);
        view.watch_taskbar_button(window, cx);
        // A window nothing has clicked in has no focused element, and the
        // app's shortcuts are capture listeners under the root: the root
        // takes the keyboard so they run until a pane or a dialog does.
        view.root_focus.focus(window, cx);
        view
    }

    /// The window's connections at start. The desktop opens This PC's and
    /// handles its events; a phone opens none, and This PC's slot is a
    /// dormant one whose commands go nowhere and which never connects.
    fn start_hosts(
        shape: RootShape,
        open_host: &Transport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Hosts {
        if shape == RootShape::Phone {
            let (tx, _) = unbounded();
            return Hosts::new(HostConn::dormant(tx, target::Target::Local));
        }
        let (tx, events) = open_host(&target::Target::Local);
        let hosts = Hosts::new(HostConn::new(tx, target::Target::Local));
        Self::forward_net_events(
            HostKey::Local,
            hosts.local().generation(),
            events,
            window,
            cx,
        );
        hosts
    }

    /// Sends a request to close the window through the quit flow; a close
    /// that goes ahead closes every pop-out window first.
    fn watch_close_request(window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            // A view that is gone has nothing to ask; let the window close.
            view.update(cx, |root, cx| {
                let close = root.on_close_requested(window, cx);
                if close {
                    root.close_popouts(cx);
                    root.close_toasts(cx);
                    root.clear_taskbar_badge(window);
                }
                close
            })
            .unwrap_or(true)
        });
    }

    /// Runs `update` on `this` with the window `cx`'s task was spawned in. The
    /// pinned gpui's `update_in` follows the root view's current window
    /// instead, which can be a pop-out window that has since closed. Fails
    /// when the view is gone or that window has closed.
    pub(crate) fn update_in_task_window<R>(
        this: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
        update: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) -> R,
    ) -> anyhow::Result<R> {
        let root = this.upgrade().context("the root view is gone")?;
        cx.update(|window, cx| root.update(cx, |root, cx| update(root, window, cx)))
    }

    /// Runs `update` on the root view in the main window, wherever the task was spawned. An open's
    /// follow-up acts there (its confirm, viewer tab and toasts are the main window's), even when a
    /// pop-out started it and has since closed. Fails only when the view or the main window is gone.
    pub(crate) fn update_in_main_window<R>(
        this: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
        update: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) -> R,
    ) -> anyhow::Result<R> {
        let root = this.upgrade().context("the root view is gone")?;
        let (main, windows) =
            cx.read_entity(&root, |root, app| (root.layouts.main(), app.windows()));
        let window = windows
            .into_iter()
            .find(|window| window.window_id() == main)
            .context("the main window is gone")?;
        cx.update_window(window, |_, window, cx| {
            root.update(cx, |root, cx| update(root, window, cx))
        })
    }

    /// Handles every event `host`'s `events` delivers, each tagged with
    /// `generation`, the connection it came on, until the view is gone.
    fn forward_net_events(
        host: HostKey,
        generation: u64,
        mut events: UnboundedReceiver<NetEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let handled = Self::update_in_task_window(&this, cx, |view, window, cx| {
                    view.on_net(&host, generation, event, window, cx);
                });
                if handled.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Opens `key` in a window of its own, or activates the open pop-out
    /// that already shows it. A pane, a grid, diff or follow tab or a
    /// session pop-out opens; a viewer, Dashboard, Costs or Plan tab, or a
    /// session the daemon does not list or no terminal can show, opens
    /// nothing and reports itself as already open.
    pub fn open_popout(
        &mut self,
        key: PopoutKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> OpenOutcome {
        let opened = key.clone();
        let outcome = self.open_popout_at(key, &PopoutPlace::Fresh, window, cx);
        if outcome == OpenOutcome::Opened {
            self.forget_minimized_popout(&opened);
        }
        outcome
    }

    /// Opens `key` as [`Self::open_popout`] does, its window at `place`, and
    /// saves it for the next launch.
    fn open_popout_at(
        &mut self,
        key: PopoutKey,
        place: &PopoutPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> OpenOutcome {
        let opens = match &key {
            PopoutKey::Pane { .. } => true,
            PopoutKey::Session { session_id, .. } => self
                .sidebar
                .sessions_of(&key.host())
                .iter()
                .find(|session| session.id == *session_id)
                .is_some_and(can_attach),
            PopoutKey::Tab { tab_id } => self.tabs.tab(tab_id).is_some_and(|tab| {
                !matches!(
                    tab.content,
                    TabContent::Viewer { .. }
                        | TabContent::Dashboard
                        | TabContent::Costs
                        | TabContent::Plan
                )
            }),
        };
        if !opens {
            tracing::debug!(?key, "nothing to show in this pop-out");
            return OpenOutcome::Existing(key);
        }
        let outcome = self.popouts.open(key.clone(), self.tabs.tabs());
        match &outcome {
            OpenOutcome::Opened => {
                if let PopoutKey::Session { session_id, .. } = &key {
                    let session = SessionRef::new(key.host(), session_id.clone());
                    self.open_session_slot(&session, window, cx);
                }
                let saved_place = match place {
                    PopoutPlace::Restored { window, .. } => window.clone(),
                    PopoutPlace::Fresh => None,
                };
                let adopted = self.adopt_open_popouts();
                if self.sidebar.save_popout(key.clone(), saved_place) || adopted {
                    self.schedule_ui_save(cx);
                }
                self.unfocus_popped_pane(&key, window, cx);
                self.update_pane_roles(cx);
                self.mark_popout_resized(&key, cx);
                // A popped running gate log tab repaints every second.
                self.arm_gates_repaint(cx);
                self.open_popout_window(key, place, window, cx);
            }
            // A restore raises nothing: the pop-out already open stays
            // where it is.
            OpenOutcome::Existing(open) | OpenOutcome::Overlaps(open) => {
                if matches!(place, PopoutPlace::Fresh) {
                    self.activate_popout(open, cx);
                }
            }
        }
        cx.notify();
        outcome
    }

    /// The main window lets go of `key`'s pane, or of a tab's panes or diff,
    /// as they pop out: a terminal, diff or gate log that had the keyboard
    /// there hands it to the main window's own focus, so the app's shortcuts
    /// work there again.
    fn unfocus_popped_pane(&self, key: &PopoutKey, window: &mut Window, cx: &mut Context<Self>) {
        let pane_ids = match key {
            PopoutKey::Pane { pane_id, .. } => vec![pane_id.clone()],
            PopoutKey::Tab { tab_id } => self
                .tab_pane_sessions(tab_id)
                .into_iter()
                .map(|(pane_id, _)| pane_id)
                .collect(),
            PopoutKey::Session { .. } => return,
        };
        let diff_focused = match key {
            PopoutKey::Tab { tab_id } => {
                self.diff_tab_focused(tab_id, window, cx)
                    || self.gate_log_has_keyboard(tab_id, window, cx)
            }
            PopoutKey::Pane { .. } | PopoutKey::Session { .. } => false,
        };
        let focused = diff_focused
            || pane_ids.iter().any(|pane_id| {
                self.panes
                    .get(pane_id)
                    .is_some_and(|slot| slot.view().read(cx).is_focused(window))
            });
        if focused {
            self.root_focus.focus(window, cx);
        }
    }

    /// Opens the window for `key`, already in the registry, at `place`: a
    /// saved place, else its cascade place on the main window's display. Its
    /// terminal or diff takes the keyboard in that window; only a fresh
    /// pop-out comes to the front, and one an update's restart found minimized
    /// reopens that way.
    fn open_popout_window(
        &mut self,
        key: PopoutKey,
        place: &PopoutPlace,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let cascade = self.popouts.cascade_index(&key).unwrap_or(0);
        let main_display = window.display(cx).map(|display| display.id());
        let cascaded = || WindowBounds::Windowed(popout_bounds(main_display, cascade, cx));
        let (display_id, bounds) = match place {
            PopoutPlace::Restored {
                window: Some(saved),
                ..
            } => placement(Some(saved), POPOUT_SIZE, cx),
            PopoutPlace::Fresh | PopoutPlace::Restored { window: None, .. } => {
                (main_display, cascaded())
            }
        };
        let (activate, minimized) = match place {
            PopoutPlace::Fresh => (true, false),
            PopoutPlace::Restored { minimized, .. } => (false, *minimized),
        };
        let show = first_show(offscreen::requested(), minimized, activate);
        let behind = show
            .opens_behind((self.is_minimized)(window))
            .then(|| window.window_handle());
        let title = self.popout_title(&key);
        let focus = self.popout_focus(&key, cx);
        let opening = PopoutOpening {
            key,
            display_id,
            bounds,
            show,
            behind,
            title,
            focus,
        };
        let root = cx.weak_entity();
        // The new window draws at once and reads this view, so it opens once
        // this update is over.
        cx.defer(move |cx| open_popout_now(&root, opening, cx));
    }

    /// The saved pop-outs named in `popouts` reopen minimized, as they were
    /// when an update quit the app; call it before the first tab list.
    pub fn reopen_minimized(&mut self, popouts: Vec<PopoutKey>) {
        self.popouts_to_minimize = popouts;
    }

    /// The user opened `key`'s pop-out while the saved one was still waiting
    /// to reopen minimized: it is no longer kept minimized.
    fn forget_minimized_popout(&mut self, key: &PopoutKey) {
        let mut waiting = std::mem::take(&mut self.popouts_to_minimize);
        waiting.retain(|saved| self.current_popout_key(saved) != *key);
        self.popouts_to_minimize = waiting;
        let mut awaiting = std::mem::take(&mut self.popouts_awaiting_hosts);
        for entry in &mut awaiting {
            if self.current_popout_key(&entry.saved.key) == *key {
                entry.minimized = false;
            }
        }
        self.popouts_awaiting_hosts = awaiting;
    }

    /// The key a pop-out saved as `key` reopens under now: a session's on its
    /// host's rehost target, a moved pane's under its new tab.
    fn current_popout_key(&self, key: &PopoutKey) -> PopoutKey {
        let key = self
            .rehosted_session_key(key)
            .unwrap_or_else(|| key.clone());
        self.followed_popout(&SavedPopout { key, window: None }).key
    }

    /// The pop-outs still waiting to reopen minimized, by the keys they are
    /// saved with, for a quit for another update to keep.
    pub(crate) fn popouts_waiting_minimized(&self) -> Vec<PopoutKey> {
        let saved = &self.sidebar.ui_state().popouts;
        let awaiting = self
            .popouts_awaiting_hosts
            .iter()
            .filter(|entry| entry.minimized)
            .map(|entry| &entry.saved.key);
        self.popouts_to_minimize
            .iter()
            .chain(awaiting)
            .filter(|key| saved.iter().any(|entry| entry.key == **key))
            .cloned()
            .collect()
    }

    /// The terminal `key`'s pop-out gives the keyboard to: a pane pop-out's
    /// pane while some tab holds it, a tab pop-out's focused pane, or a
    /// session pop-out's own terminal. The pane is judged by its id, not by
    /// the tab the key names, so the fold in which a moved pane is in its old
    /// tab and its new one still finds it.
    pub(crate) fn popout_terminal(
        &self,
        key: &PopoutKey,
    ) -> Option<gpui::Entity<term_view::TerminalPane>> {
        match key {
            PopoutKey::Pane { pane_id, .. } => {
                popouts::pane_in_tabs(pane_id, self.tabs.tabs())?;
            }
            PopoutKey::Tab { tab_id } => {
                let pane_id = self.tabs.focused_pane(tab_id)?;
                return self.panes.get(&pane_id).map(|slot| slot.view().clone());
            }
            PopoutKey::Session { .. } => {}
        }
        let slot_id = popouts::terminal_slot(key)?;
        self.panes.get(&slot_id).map(|slot| slot.view().clone())
    }

    /// What takes the keyboard in `key`'s pop-out window: a popped diff
    /// tab's view or gate log tab, else [`Self::popout_terminal`]. A terminal
    /// whose pane shows its chat is not drawn and takes nothing.
    pub(crate) fn popout_focus(&self, key: &PopoutKey, cx: &App) -> Option<gpui::FocusHandle> {
        if let PopoutKey::Tab { tab_id } = key
            && let Some(focus) = self
                .diff_tab_focus(tab_id, cx)
                .or_else(|| self.gate_log_popout_focus(tab_id))
        {
            return Some(focus);
        }
        let terminal = self.popout_terminal(key)?;
        let terminal = terminal.read(cx);
        if self.pane_view(terminal.pane_id()).hides_terminal() {
            return None;
        }
        Some(terminal.focus_handle())
    }

    /// The pop-out window of terminal `pane_id` (a pane's, or a session
    /// pop-out's) became active with that terminal focused (`shown`), or
    /// stopped being either: a session shown that way counts as shown, so
    /// its finished turn is seen.
    pub(crate) fn popout_terminal_focus(
        &mut self,
        pane_id: &str,
        shown: bool,
        cx: &mut Context<Self>,
    ) {
        if shown {
            self.popout_focused = Some(pane_id.to_owned());
            if let Some(session) = self.popout_focused_session() {
                self.mark_session_seen(Some(&session.host), &session.id, cx);
            }
        } else if self.popout_focused.as_deref() == Some(pane_id) {
            self.popout_focused = None;
        }
        cx.notify();
    }

    /// The session a pop-out's terminal shows with its window's keyboard,
    /// while that pane, its tab or that session is still popped out.
    fn popout_focused_session(&self) -> Option<SessionRef> {
        let pane_id = self.popout_focused.as_deref()?;
        if let Some(session) = popouts::slot_session(pane_id) {
            let key = PopoutKey::session(&session.host, &session.id);
            return self.popouts.is_open(&key).then_some(session);
        }
        if self.tab_popout_of_pane(pane_id).is_some() {
            return self.panes.get(pane_id)?.session_ref();
        }
        self.popouts.popped_key(pane_id)?;
        let pane = popouts::pane_in_tabs(pane_id, self.tabs.tabs())?;
        Some(SessionRef::new(pane.host.clone(), pane.session?))
    }

    /// Closes the pop-outs whose content has gone: a pane pop-out whose pane
    /// is in no tab, or a tab pop-out whose tab is. A pane pop-out whose
    /// session the daemon removed stays open, as a session pop-out does.
    /// Their panes take their roles in the main window back.
    fn prune_popouts(&mut self, cx: &mut Context<Self>) {
        let gone = self.popouts.prune(&self.tabs);
        if gone.is_empty() {
            return;
        }
        self.update_pane_roles(cx);
        for key in &gone {
            tracing::debug!(?key, "closing a pop-out whose content has gone");
            if self.sidebar.forget_saved_popout(key) {
                self.schedule_ui_save(cx);
            }
            self.mark_popout_resized(key, cx);
            if let Some(handle) = self.take_popout_window(key) {
                close_popout_window(key, handle, cx);
            }
        }
        cx.notify();
    }

    /// Brings `key`'s pop-out window to the front and gives the keyboard to
    /// its pane's terminal or its diff; a cloaked client never activates a
    /// window.
    fn activate_popout(&self, key: &PopoutKey, cx: &mut Context<Self>) {
        let Some(popout) = self.popout_windows.get(key) else {
            return;
        };
        let handle = popout.handle;
        let focus = self.popout_focus(key, cx);
        let activate = !offscreen::requested();
        let key = key.clone();
        cx.defer(move |cx| {
            let raised = handle.update(cx, |_, window, cx| {
                if activate {
                    window.activate_window();
                }
                if let Some(focus) = &focus {
                    focus.focus(window, cx);
                }
            });
            if let Err(err) = raised {
                tracing::warn!(?key, "activating a pop-out window: {err:#}");
            }
        });
    }

    /// Docks `key` back: its content returns to the main window, and its
    /// window closes if it is still open. Nothing goes to the daemon.
    pub fn dock_back(&mut self, key: &PopoutKey, cx: &mut Context<Self>) {
        if let Some(handle) = self.forget_popout(key, SavedRemoval::AtOnce, cx) {
            close_popout_window(key, handle, cx);
        }
    }

    /// Drops `key` from the open pop-outs without touching its window, as
    /// its own close request does; the window it had, if any. It is no
    /// longer saved for the next launch, as `removal` says, unless its
    /// window closes because the app is quitting. A docked-back tab's panes
    /// follow their focus in the main window again, and when it is the main
    /// window's active tab its focused pane or its diff takes the keyboard
    /// there.
    fn forget_popout(
        &mut self,
        key: &PopoutKey,
        removal: SavedRemoval,
        cx: &mut Context<Self>,
    ) -> Option<WindowHandle<PopoutView>> {
        if !self.quitting() {
            let adopted = self.adopt_open_popouts();
            let forgotten = match removal {
                SavedRemoval::AtOnce => self.sidebar.forget_saved_popout(key),
                SavedRemoval::UnlessQuitFollows => self.sidebar.close_saved_popout(key),
            };
            if adopted || forgotten {
                self.schedule_ui_save(cx);
            }
        }
        let closed = self.popouts.close(key);
        if closed {
            if let PopoutKey::Session { session_id, .. } = key {
                self.drop_session_slot(&SessionRef::new(key.host(), session_id.clone()), cx);
            }
            self.update_pane_roles(cx);
            self.mark_popout_resized(key, cx);
        }
        let handle = self.take_popout_window(key);
        if let PopoutKey::Tab { tab_id } = key
            && closed
        {
            self.follow_pane_focus_windows(cx);
            if self.tabs.active_id() == Some(tab_id.as_str()) {
                Self::in_window(self.layouts.main(), cx, |root, window, cx| {
                    if !root.overlay_open() {
                        root.focus_active_pane(window, cx);
                    }
                });
            }
        }
        cx.notify();
        handle
    }

    /// Drops `key`'s window from the open pop-out windows, its grid layout
    /// with it; the window it had, if any. A divider drag that started in
    /// that window ends there, sending the ratio it set, as a release does.
    fn take_popout_window(&mut self, key: &PopoutKey) -> Option<WindowHandle<PopoutView>> {
        let handle = self.popout_windows.remove(key)?.handle;
        let window_id = AnyWindowHandle::from(handle).window_id();
        if self.drag_started_in(window_id) {
            self.finish_drag();
        }
        self.layouts.forget(window_id);
        self.drop_window_overlays(window_id);
        Some(handle)
    }

    /// Drops the pop-out whose window is `window_id`, as that window's own
    /// close request does; the window's key may have followed its pane to
    /// another tab since it opened.
    pub(crate) fn forget_popout_window(&mut self, window_id: WindowId, cx: &mut Context<Self>) {
        let key = self
            .popout_windows
            .iter()
            .find(|(_, popout)| AnyWindowHandle::from(popout.handle).window_id() == window_id)
            .map(|(key, _)| key.clone());
        if let Some(key) = key {
            self.forget_popout(&key, SavedRemoval::UnlessQuitFollows, cx);
        } else {
            tracing::debug!(?window_id, "a closed window is no open pop-out");
        }
    }

    /// A tab change moved popped panes to other tabs: their pop-outs follow
    /// them, windows and all.
    fn follow_popout_moves(&mut self, cx: &mut Context<Self>) {
        for (old, new) in self.popouts.follow_moves(&self.tabs) {
            if self
                .sidebar
                .rekey_saved_popout(&old, new.clone(), SavedKeyClash::KeepMoved)
            {
                self.schedule_ui_save(cx);
            }
            let Some(popout) = self.popout_windows.remove(&old) else {
                continue;
            };
            follow_popout_window(new.clone(), popout.handle, cx);
            self.popout_windows.insert(new, popout);
        }
    }

    /// Whether `session`, host and id both, has a pop-out window of its own,
    /// so a restart from any window reopens the copy there.
    pub(crate) fn has_session_popout(&self, session: &SessionRef) -> bool {
        self.popouts
            .session_key(session)
            .is_some_and(|key| self.popout_windows.contains_key(key))
    }

    /// `old`, whose session pop-out is open, now shows as `new`: a restart
    /// of it on the same host, or the same session on the host `old`'s
    /// host moved to. The pop-out, its window and its terminal now show
    /// `new`, on `new`'s host.
    pub(crate) fn rekey_session_popout(
        &mut self,
        old: &SessionRef,
        new: &SessionRef,
        cx: &mut Context<Self>,
    ) {
        let Some(old_key) = self.popouts.session_key(old).cloned() else {
            tracing::debug!(?old, "the session's pop-out has closed");
            return;
        };
        let new_key = PopoutKey::session(&new.host, &new.id);
        self.popouts.rekey(&old_key, new_key.clone());
        if self
            .sidebar
            .rekey_saved_popout(&old_key, new_key.clone(), SavedKeyClash::KeepMoved)
        {
            self.schedule_ui_save(cx);
        }
        if let Some(popout) = self.popout_windows.remove(&old_key) {
            follow_popout_window(new_key.clone(), popout.handle, cx);
            self.popout_windows.insert(new_key.clone(), popout);
        }
        self.rekey_session_slot(old, new, cx);
        self.update_pane_roles(cx);
        self.mark_popout_resized(&new_key, cx);
        self.refresh_popout_titles(cx);
        cx.notify();
    }

    /// `key` on its host's rehost target, for a session key of a host the
    /// window let go that has one; none otherwise.
    fn rehosted_session_key(&self, key: &PopoutKey) -> Option<PopoutKey> {
        let PopoutKey::Session { session_id, .. } = key else {
            return None;
        };
        let target = self.rehost_target(&key.host())?;
        Some(PopoutKey::session(&target, session_id))
    }

    /// Each open session pop-out of a host the window let go moves, in its
    /// own window, to that host's rehost target once the target has listed
    /// its session since its `Welcome`; one whose target already has a
    /// pop-out of that session, or another pop-out moving there in the same
    /// pass, stays.
    pub(crate) fn follow_rehosted_session_popouts(&mut self, cx: &mut Context<Self>) {
        let mut claimed: HashSet<PopoutKey> = HashSet::new();
        let moves: Vec<(SessionRef, SessionRef)> = self
            .popouts
            .keys()
            .iter()
            .filter_map(|key| {
                let to = self.rehosted_session_key(key)?;
                let PopoutKey::Session { session_id, .. } = &to else {
                    return None;
                };
                let target = to.host();
                let listed = self.listed_since_welcome(&target)
                    && self
                        .sidebar
                        .sessions_of(&target)
                        .iter()
                        .any(|session| session.id == *session_id);
                let free = !self.popouts.is_open(&to) && !claimed.contains(&to);
                (listed && free && claimed.insert(to.clone())).then(|| {
                    (
                        SessionRef::new(key.host(), session_id.clone()),
                        SessionRef::new(target, session_id.clone()),
                    )
                })
            })
            .collect();
        for (old, new) in moves {
            tracing::info!(
                ?old,
                ?new,
                "a session pop-out follows its session to the host that reaches its daemon"
            );
            self.rekey_session_popout(&old, &new, cx);
        }
    }

    /// Sets each open pop-out window's title to what its content now reads,
    /// after a rename or a re-bind; a title that did not change is left.
    fn refresh_popout_titles(&mut self, cx: &mut Context<Self>) {
        let titles: Vec<(PopoutKey, String)> = self
            .popout_windows
            .keys()
            .map(|key| (key.clone(), self.popout_title(key)))
            .collect();
        for (key, title) in titles {
            let Some(popout) = self.popout_windows.get_mut(&key) else {
                continue;
            };
            if title == popout.title {
                continue;
            }
            let handle = popout.handle;
            popout.title.clone_from(&title);
            let shown = key.clone();
            cx.defer(move |cx| {
                let set = handle.update(cx, |_, window, _| window.set_window_title(&title));
                if let Err(err) = set {
                    tracing::debug!(?shown, "retitling a pop-out window: {err:#}");
                }
            });
        }
    }

    /// What `key`'s pop-out window is titled, read against its host's
    /// sessions and agents: a pane's session's host, from the layout.
    fn popout_title(&self, key: &PopoutKey) -> String {
        let host = match key {
            // An empty pane names no host, and is titled as empty on any.
            PopoutKey::Pane { .. } => key.hosts(self.tabs.tabs()).pop().unwrap_or(HostKey::Local),
            PopoutKey::Tab { .. } | PopoutKey::Session { .. } => key.host(),
        };
        popouts::title(
            key,
            &self.sidebar.shown_tabs(self.tabs.tabs()),
            self.sidebar.sessions_of(&host),
            self.sidebar.label_agents(&host),
        )
    }

    /// `key`'s terminal, or a tab's every terminal, moves between windows or
    /// opens in one: its next size claims its session.
    fn mark_popout_resized(&self, key: &PopoutKey, cx: &mut Context<Self>) {
        match key {
            PopoutKey::Tab { tab_id } => self.mark_tab_panes_resized(tab_id, cx),
            PopoutKey::Pane { .. } | PopoutKey::Session { .. } => {
                if let Some(slot_id) = popouts::terminal_slot(key) {
                    self.mark_pane_resized(&slot_id, cx);
                }
            }
        }
    }

    /// Closes every pop-out window, as the main window closes.
    fn close_popouts(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<PopoutKey> = self.popout_windows.keys().cloned().collect();
        for key in keys {
            self.popouts.close(&key);
            if let PopoutKey::Session { session_id, .. } = &key {
                self.drop_session_slot(&SessionRef::new(key.host(), session_id.clone()), cx);
            }
            if let Some(handle) = self.take_popout_window(&key) {
                close_popout_window(&key, handle, cx);
            }
        }
    }

    /// Whether pane `pane_id` of tab `tab_id` draws in a pop-out window.
    #[must_use]
    pub fn is_popped_out(&self, tab_id: &str, pane_id: &str) -> bool {
        self.popouts.is_open(&PopoutKey::Pane {
            tab_id: tab_id.to_owned(),
            pane_id: pane_id.to_owned(),
        })
    }

    /// Whether tab `tab_id` draws in a pop-out window of its own.
    #[must_use]
    pub fn is_tab_popped(&self, tab_id: &str) -> bool {
        self.popouts.is_open(&PopoutKey::Tab {
            tab_id: tab_id.to_owned(),
        })
    }

    /// Each popped-out tab with the pane it focuses.
    fn popped_tab_focus(&self) -> Vec<(String, Option<String>)> {
        self.popouts
            .keys()
            .iter()
            .filter_map(|key| match key {
                PopoutKey::Tab { tab_id } => Some((tab_id.clone(), self.tabs.focused_pane(tab_id))),
                PopoutKey::Pane { .. } | PopoutKey::Session { .. } => None,
            })
            .collect()
    }

    /// A tab change moved a popped tab's focus (a new pane, or the focused
    /// one closed): the pane it focuses now takes its pop-out's keyboard,
    /// whichever tab the main window shows. `before` is
    /// [`Self::popped_tab_focus`] from before the change.
    fn focus_moved_popped_panes(
        &self,
        before: Vec<(String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay_open() {
            return;
        }
        for (tab_id, was) in before {
            if !self.is_tab_popped(&tab_id) {
                continue;
            }
            if let Some(now) = self.tabs.focused_pane(&tab_id)
                && was.as_ref() != Some(&now)
            {
                self.focus_pane_where_drawn(&now, window, cx);
            }
        }
    }

    /// The tab window `here` draws as a grid: the main window's active tab
    /// unless it is popped out, or a tab pop-out's own tab.
    pub(crate) fn window_tab(&self, here: WindowId) -> Option<&TabEntry> {
        if here == self.layouts.main() {
            return self
                .tabs
                .active_tab()
                .filter(|tab| !self.is_tab_popped(&tab.id));
        }
        self.popout_windows
            .iter()
            .find_map(|(key, popout)| match key {
                PopoutKey::Tab { tab_id }
                    if AnyWindowHandle::from(popout.handle).window_id() == here =>
                {
                    self.tabs.tab(tab_id)
                }
                _ => None,
            })
    }

    /// Whether pane `pane_id` draws in a pop-out window, whichever tab the
    /// pop-out's key names.
    #[must_use]
    pub fn is_pane_popped(&self, pane_id: &str) -> bool {
        self.popouts.popped_key(pane_id).is_some()
    }

    /// How many pop-out windows are open.
    #[must_use]
    pub fn popout_count(&self) -> usize {
        self.popouts.keys().len()
    }

    /// Each open session pop-out whose window the window tracks, as its
    /// host and session id, in the order they opened.
    #[must_use]
    pub fn popout_window_sessions(&self) -> Vec<(HostKey, String)> {
        self.popouts
            .keys()
            .iter()
            .filter(|key| self.popout_windows.contains_key(*key))
            .filter_map(|key| match key {
                PopoutKey::Session { session_id, .. } => Some((key.host(), session_id.clone())),
                PopoutKey::Pane { .. } | PopoutKey::Tab { .. } => None,
            })
            .collect()
    }

    /// The sidebar's containers for the view it shows, in the order it
    /// shows them; while host groups show, host by host, leaving out the
    /// rows of a folded host. The keyboard walks these, so it skips the
    /// host headers.
    #[must_use]
    pub fn sidebar_containers(&self) -> Vec<Container> {
        match self.sidebar.sidebar_view() {
            SidebarView::Repos => {
                let groups = self.sidebar.host_groups();
                if groups.is_empty() {
                    self.sidebar.display_containers()
                } else {
                    groups
                        .into_iter()
                        .filter(|group| !group.collapsed)
                        .flat_map(|group| group.containers)
                        .collect()
                }
            }
            SidebarView::Tabs if self.tabs.is_loaded() => {
                self.sidebar.tab_containers(self.tabs.tabs())
            }
            SidebarView::Tabs => Vec::new(),
        }
    }

    /// The `.code-workspace` file This PC's DIR or SH container folder at
    /// `path` holds, once its scan answered; `None` while the answer is
    /// pending or empty.
    #[must_use]
    pub fn cwd_workspace_suggestion(&self, path: &str) -> Option<&VscodeWorkspaceSuggestion> {
        self.cwd_workspace_suggestion_on(&HostKey::Local, path)
    }

    /// The `.code-workspace` file `host`'s DIR or SH container folder at
    /// `path` holds, once its scan answered; `None` while the answer is
    /// pending or empty.
    #[must_use]
    pub fn cwd_workspace_suggestion_on(
        &self,
        host: &HostKey,
        path: &str,
    ) -> Option<&VscodeWorkspaceSuggestion> {
        self.cwd_workspace_scans
            .get(&(host.clone(), scan_key(path)))
            .and_then(Option::as_ref)
    }

    /// Asks each DIR or SH container's own host to scan its folder for a
    /// `.code-workspace` file, once per distinct folder on each host's
    /// connection, while that connection is open.
    fn scan_unseen_cwd_paths(&mut self) {
        for container in self.sidebar.containers() {
            if !matches!(container.kind, ContainerKind::Shell | ContainerKind::Dir) {
                continue;
            }
            let Some(path) = container.path else {
                continue;
            };
            let host = container.host;
            if !self.conn_of(&host).is_some_and(Connection::is_open) {
                continue;
            }
            let key = (host, scan_key(&path));
            if self.cwd_workspace_scans.contains_key(&key) {
                continue;
            }
            let host = key.0.clone();
            self.cwd_workspace_scans.insert(key, None);
            self.send_to(&host, ClientMessage::ScanVscodeWorkspaces { path });
        }
    }

    /// How the sessions panel groups its sessions.
    #[must_use]
    pub fn sidebar_view(&self) -> SidebarView {
        self.sidebar.sidebar_view()
    }

    /// Which repo and workspace rows the repos view shows.
    #[must_use]
    pub fn repo_filter(&self) -> RepoFilter {
        self.sidebar.repo_filter()
    }

    /// The container row the sidebar's keys act on, if any.
    #[must_use]
    pub fn sidebar_row_focus(&self) -> Option<&str> {
        self.row_focus.as_deref()
    }

    /// How many sessions are abandoned, the set the ⋯ menu's bulk resume
    /// acts on.
    #[must_use]
    pub fn sidebar_abandoned_count(&self) -> usize {
        self.sidebar.abandoned_count()
    }

    /// Which tabs show session `id`, as its leaf's pill tells it; `None`
    /// until the daemon's tab list is in, when leaves show no pill, and in
    /// the Tabs view for a session a tab shows
    /// ([`sidebar_view::shown_pill`]).
    #[must_use]
    pub fn leaf_tab_pill(&self, id: &str) -> Option<TabPill> {
        self.leaf_tab_pill_on(&self.host_of_session(id), id)
    }

    /// As [`Self::leaf_tab_pill`], for the leaf of `host`'s session `id`.
    #[must_use]
    pub fn leaf_tab_pill_on(&self, host: &HostKey, id: &str) -> Option<TabPill> {
        if !self.tabs.is_loaded() {
            return None;
        }
        let shown = SessionRef::new(host.clone(), id);
        let pill = self.leaf_pills().remove(&shown);
        sidebar_view::shown_pill(
            pill.unwrap_or(TabPill::Unbound),
            self.sidebar.sidebar_view(),
        )
    }

    /// The tab pill of each sidebar leaf, by host and session id: the panes
    /// that show that host's session.
    pub(crate) fn leaf_pills(&self) -> HashMap<SessionRef, TabPill> {
        tab_pills(&self.sidebar.shown_tabs(self.tabs.tabs()))
    }

    /// Groups the sessions panel by `view`, saving the choice when it
    /// changed.
    pub(crate) fn set_sidebar_view(&mut self, view: SidebarView, cx: &mut Context<Self>) {
        if self.sidebar.set_sidebar_view(view) {
            self.row_focus = None;
            self.preselected_target = None;
            self.save_ui();
        }
        cx.notify();
    }

    /// Shows every repo and workspace row, or only the active ones, saving
    /// the choice when it changed.
    pub(crate) fn set_repo_filter(&mut self, filter: RepoFilter, cx: &mut Context<Self>) {
        if self.sidebar.set_repo_filter(filter) {
            self.row_focus = None;
            self.preselected_target = None;
            self.save_ui();
        }
        cx.notify();
    }

    /// The unbound pill or the menu's Add to new tab: opens `host`'s session
    /// `id` in a new tab, when that host lists it and it can be shown in a
    /// pane.
    pub(crate) fn open_in_new_tab(&mut self, host: &HostKey, id: &str) {
        if !self.sidebar.session_on(host, id).is_some_and(can_attach) {
            return;
        }
        let request_id = new_request_id();
        self.tabs.arm_create(&request_id);
        self.tabs.arm_bind(
            &SessionRef::new(host.clone(), id),
            BindTarget::Request(request_id.clone()),
        );
        self.send_to(
            &HostKey::Local,
            Placement::NewTab.message(host, id, Some(request_id)),
        );
    }

    /// What the client may do on the daemon it connects to now.
    fn capabilities(&self) -> Capabilities {
        Capabilities::for_target(self.conn().target())
    }

    /// Asks this PC's `pick` picker, opening at `start`, and hands its
    /// answer to `then`. Every picker goes through here: none opens on a
    /// remote host (returns `false`), and an answer that lands after the
    /// target turned remote reaches `then` as a cancel.
    fn pick_local(
        &mut self,
        pick: Pick,
        start: Option<PathBuf>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<PathBuf>, &mut Context<Self>) + 'static,
    ) -> bool {
        if !self.capabilities().opens_local_files() {
            tracing::info!(?pick, "no picker opens on a remote host");
            return false;
        }
        let picked = match &pick {
            Pick::Folder => (self.pick_folder)(cx, start),
            Pick::File(filter) => (self.pick_file)(cx, start, filter.clone()),
        };
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            // Fails only when the view is gone, and its window with it.
            this.update(cx, |this, cx| {
                let picked = if this.capabilities().opens_local_files() {
                    picked
                } else {
                    if picked.is_some() {
                        tracing::info!(
                            ?pick,
                            "dropping a pick that landed after the switch to a remote host"
                        );
                    }
                    None
                };
                then(this, picked, cx);
            })
            .ok();
        })
        .detach();
        true
    }

    /// Whether the sidebar is hidden.
    #[must_use]
    pub fn sidebar_collapsed(&self) -> bool {
        self.sidebar.is_collapsed()
    }

    /// The tab on screen.
    #[must_use]
    pub fn active_tab_id(&self) -> Option<&str> {
        self.tabs.active_id()
    }

    /// Every tab's id, in strip order.
    #[must_use]
    pub fn tab_ids(&self) -> Vec<String> {
        self.tabs.tabs().iter().map(|tab| tab.id.clone()).collect()
    }

    /// Whether anything holds the main window that the jump palette must not
    /// open over: a dialog, modal or Settings ([`Self::overlay_open`]), any
    /// menu, the flyout or accounts popover, the sidebar's More menu, or the
    /// connecting overlay.
    pub(crate) fn main_window_held(&self) -> bool {
        self.overlay_open()
            || self.menu_open()
            || self.footer_menu_open()
            || self.sidebar_more_open()
            || self.conn().overlay().is_some()
    }

    /// Whether a dialog, modal or menu is drawn over the panes and holds the
    /// keyboard: the Settings modal, the spawn, Shell…, Fetch file…,
    /// delete-worktree, repo/workspace Remove, discard, stash drop, run,
    /// recover, Manage worktrees, layout chooser, cleanup-failed, exit and
    /// pane dialogs and menus, a modal notice, or the jump palette.
    fn overlay_open(&self) -> bool {
        self.spawn_dialog.is_some()
            || self.quick_jump.is_some()
            || self.shell_dialog.is_some()
            || self.fetch_dialog.is_some()
            || self.host_path_prompt.is_some()
            || self.appearance_editor.is_some()
            || self.worktrees_manager.is_some()
            || self.recover.is_some()
            || self.pairing_dialog_open()
            || self.device_pairing_open()
            || self.delete_dialog.is_some()
            || self.repo_remove.dialog().is_some()
            || self.workspace_creator.is_some()
            || self.preset_wizard.is_some()
            || self.vscode_prompt_open()
            || self.changes.discard.is_some()
            || self.changes.file_menu.is_some()
            || self.stash.drop.is_some()
            || self.host_update_dialog.is_some()
            || self.run_confirm.is_some()
            || self.notices.has_modal()
            || self.layout_chooser.is_some()
            || self.host_rebind.is_some()
            || !self.cleanup_failed.is_empty()
            || self.start_notice.is_some()
            || self.exit.is_some()
            || self.open_in_main(Overlay::PaneClose)
            || self.tab_close.is_some()
            || self.pane_ui.move_panes.is_some()
            || self.open_in_main(Overlay::EmptyPaneMenu)
            || self.open_in_main(Overlay::PaneOverflowMenu)
            || self.connection_picker.is_some()
            || self.themes_modal.is_some()
            || self.whats_new.is_some()
    }

    /// Whether a pane of the tab on screen shows `session_id` with nothing
    /// drawn over the panes; a diff tab shows none.
    pub(crate) fn session_on_screen(&self, session_id: &str) -> bool {
        !self.overlay_open()
            && self
                .tabs
                .active_tab()
                .and_then(TabEntry::grid)
                .is_some_and(|grid| {
                    crate::tabs::collect_panes(grid)
                        .iter()
                        .any(|pane| pane.session == Some(session_id))
                })
    }

    /// The panes of the tab on screen.
    #[must_use]
    pub fn active_pane_ids(&self) -> Vec<String> {
        self.tabs
            .active_tab()
            .and_then(TabEntry::grid)
            .map_or_default(|grid| {
                crate::tabs::collect_panes(grid)
                    .into_iter()
                    .map(|pane| pane.id.to_owned())
                    .collect()
            })
    }

    /// The tab whose name is being edited.
    #[must_use]
    pub fn renaming_tab(&self) -> Option<&str> {
        self.renaming.as_ref().map(Rename::tab_id)
    }

    /// Pane `pane_id`'s visible screen, one string per row with trailing
    /// blanks trimmed.
    #[must_use]
    pub fn pane_grid_text(&self, pane_id: &str, cx: &App) -> Option<Vec<String>> {
        let slot = self.panes.get(pane_id)?;
        Some(slot.view().read(cx).grid_text())
    }

    /// Pane `pane_id`'s visible screen as one string, a soft-wrapped line
    /// joined with no newline where it wrapped.
    #[must_use]
    pub fn pane_visible_text(&self, pane_id: &str, cx: &App) -> Option<String> {
        let slot = self.panes.get(pane_id)?;
        Some(slot.view().read(cx).visible_text())
    }

    /// Whether the sidebar has the main window's keyboard.
    #[must_use]
    pub fn sidebar_focused(&self, window: &Window) -> bool {
        self.sidebar_focus.is_focused(window)
    }

    /// The id of pane `pane_id`'s terminal, which stays the same for as long
    /// as the pane keeps its terminal.
    #[must_use]
    pub fn pane_terminal_id(&self, pane_id: &str) -> Option<gpui::EntityId> {
        Some(self.panes.get(pane_id)?.view().entity_id())
    }

    /// Pane `pane_id`'s terminal, for driving its input directly (the phone's
    /// key bar).
    #[must_use]
    pub fn pane_terminal(&self, pane_id: &str) -> Option<gpui::Entity<term_view::TerminalPane>> {
        Some(self.panes.get(pane_id)?.view().clone())
    }

    /// Pane `pane_id`'s text input, which the platform drives with typed
    /// characters and the IME's composition.
    #[must_use]
    pub fn pane_input_handler(&self, pane_id: &str) -> Option<impl InputHandler + use<>> {
        let view = self.panes.get(pane_id)?.view().clone();
        Some(ElementInputHandler::new(Bounds::default(), view))
    }

    /// The marked text pane `pane_id` draws at its cursor: an IME
    /// composition or a pending dead key.
    #[must_use]
    pub fn pane_preedit(&self, pane_id: &str, cx: &App) -> Option<String> {
        let slot = self.panes.get(pane_id)?;
        slot.view().read(cx).preedit().map(str::to_owned)
    }

    /// The font settings pane `pane_id` renders with.
    #[must_use]
    pub fn pane_font(&self, pane_id: &str, cx: &App) -> Option<fonts::FontSettings> {
        let slot = self.panes.get(pane_id)?;
        Some(slot.view().read(cx).font().clone())
    }

    /// Makes `settings` the app's terminal font: saved as the default every
    /// new pane starts from, and the size every pane falls back to. Each
    /// open pane re-applies the size it resolves to, with this family and
    /// weight.
    pub fn set_app_font(&mut self, settings: fonts::FontSettings, cx: &mut Context<Self>) {
        self.sidebar.set_terminal_font(settings.normalized());
        self.after_font_change(cx);
    }

    /// Makes `width` (`None`: the default) the app's terminal frame width:
    /// saved on this machine, and the width every pane whose session and
    /// container set none draws its frame band at.
    pub fn set_app_frame_width(&mut self, width: Option<u16>, cx: &mut Context<Self>) {
        self.sidebar.set_terminal_frame_width(width);
        self.save_ui();
        self.apply_pane_fonts(false, cx);
        cx.notify();
    }

    /// Makes `family` (`None`: the default) the family the interface draws
    /// in: saved on this machine and applied to every window at once.
    pub fn set_ui_font(&mut self, family: Option<String>, cx: &mut Context<Self>) {
        self.sidebar.set_ui_font_family(family);
        let stored = self.sidebar.ui_state().ui_font_family.as_deref();
        // The open editor has the installed families listed already.
        match self.appearance_editor.as_ref() {
            Some(editor) => fonts::set_ui_family_among(stored, editor.system_families(), cx),
            None => fonts::set_ui_family(stored, cx),
        }
        self.save_ui();
        cx.refresh_windows();
    }

    /// Makes `offset` (clamped to [`fonts::UI_TEXT_SIZE_OFFSETS`]) the whole
    /// pixels added to every UI text size: saved on this machine and applied
    /// to every window at once.
    pub fn set_ui_text_size(&mut self, offset: i8, cx: &mut Context<Self>) {
        self.sidebar.set_ui_text_size(offset);
        fonts::set_ui_text_size(self.sidebar.ui_state().ui_text_size, cx);
        self.save_ui();
        cx.refresh_windows();
    }

    /// Saves the phone's Quick replies for `set`: `groups`, or `None` for the
    /// built-in set. The open Quick dock redraws with them.
    pub fn set_phone_replies(
        &mut self,
        set: ReplySet,
        groups: Option<Vec<ReplyGroup>>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.set_phone_replies(set, groups);
        self.save_ui();
        cx.refresh_windows();
    }

    /// Saves the phone's key grid: `keys`, or `None` for the built-in grid.
    /// The open Terminal key bar and Keys dock redraw with it.
    pub fn set_phone_keys(&mut self, keys: Option<Vec<GridKey>>, cx: &mut Context<Self>) {
        self.sidebar.set_phone_keys(keys);
        self.save_ui();
        cx.refresh_windows();
    }

    /// Saves how the phone's Home orders its sessions; Desktop tabs asks
    /// each open host that can list its layouts for them. Home redraws.
    pub fn set_phone_order(&mut self, order: sidebar::PhoneOrder, cx: &mut Context<Self>) {
        self.sidebar.set_phone_order(order);
        self.save_ui();
        self.ask_every_phone_layout();
        cx.notify();
    }

    /// Saves whether the phone's Home gathers the sessions waiting on the
    /// owner at each host's top; Home redraws.
    pub fn set_phone_needs_you_first(&mut self, on: bool, cx: &mut Context<Self>) {
        self.sidebar.set_phone_needs_you_first(on);
        self.save_ui();
        cx.notify();
    }

    /// Saves whether the phone in two panes hides Home's list beside a
    /// shown session; the phone redraws.
    pub fn set_phone_list_collapsed(&mut self, on: bool, cx: &mut Context<Self>) {
        self.sidebar.set_phone_list_collapsed(on);
        self.save_ui();
        cx.notify();
    }

    /// While the phone's order is Desktop tabs, asks `host` for its layouts
    /// when its connection is open and lists `host_layouts`; the reply is
    /// matched to the request. On the phone, a host whose open connection
    /// does not list it holds no layout: the one kept is forgotten.
    fn ask_phone_layouts(&mut self, host: &HostKey) {
        let supports = self
            .conn_of(host)
            .filter(|conn| conn.is_open())
            .map(|conn| conn.supports(protocol::FEATURE_HOST_LAYOUTS));
        if self.shape == RootShape::Phone && supports == Some(false) {
            self.phone_layouts.forget(host);
            return;
        }
        let wanted = self.shape == RootShape::Phone
            && self.sidebar.ui_state().phone_order == sidebar::PhoneOrder::DesktopTabs
            && supports == Some(true);
        if !wanted {
            return;
        }
        let request_id = new_request_id();
        tracing::debug!(?host, "phone: asking for the host's layouts");
        self.phone_layouts.asked(host, request_id.clone());
        self.send_to(
            host,
            ClientMessage::ListHostLayouts {
                request_id: Some(request_id),
            },
        );
    }

    /// [`Self::ask_phone_layouts`] for every saved host.
    fn ask_every_phone_layout(&mut self) {
        let hosts: Vec<HostKey> = self
            .sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .filter_map(|saved| Some(HostKey::of(&saved.target().ok()?)))
            .collect();
        for host in &hosts {
            self.ask_phone_layouts(host);
        }
    }

    /// `host`'s `HostLayouts` answering the phone's request: the desktop's
    /// own layout there is kept, and Home redraws.
    fn on_phone_layouts_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) {
        if let DaemonMessage::HostLayouts {
            host_name,
            layouts,
            request_id,
        } = msg
            && self.phone_layouts.on_reply(
                host,
                host_name.as_deref(),
                layouts,
                request_id.as_deref(),
            )
        {
            tracing::debug!(?host, layouts = layouts.len(), "phone: the host's layouts");
            cx.notify();
        }
    }

    /// Makes `weight` (one of [`fonts::UI_WEIGHTS`]) the interface's body
    /// weight, every other UI weight moving with it: saved on this machine
    /// and applied to every window at once.
    pub fn set_ui_weight(&mut self, weight: u16, cx: &mut Context<Self>) {
        self.sidebar.set_ui_font_weight(weight);
        fonts::set_ui_weight(self.sidebar.ui_state().ui_font_weight, cx);
        self.save_ui();
        cx.refresh_windows();
    }

    /// Makes `theme` the one the interface draws in, and redraws every
    /// window in it. Every open terminal repaints with its new palette, in
    /// place: nothing is reattached or reloaded.
    pub fn set_theme(&mut self, theme: ui_theme::UiTheme, cx: &mut Context<Self>) {
        ui_theme::set_theme(theme, cx);
        self.sidebar
            .set_theme_base(appearance::ThemeBase::of(&theme));
        self.apply_pane_fonts(false, cx);
        cx.refresh_windows();
    }

    /// Makes the theme `id` names the one the interface draws in, and saves
    /// the selection here so the next launch boots in it. An id that loads
    /// nothing returns its error and changes nothing.
    pub fn select_theme(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), theme_store::ThemeError> {
        let theme = theme_store::load_selection(self.themes_dir.as_deref(), id)?;
        self.sidebar.set_theme_id(Some(id.to_owned()));
        self.set_theme(theme, cx);
        self.save_ui();
        Ok(())
    }

    /// Every theme the phone's Appearance page offers: the built-ins, then
    /// the user themes under the config dir that load.
    #[must_use]
    pub(crate) fn theme_entries(&self) -> Vec<theme_store::ThemeEntry> {
        theme_store::ThemeStore::new(self.themes_dir.clone().unwrap_or_default()).list()
    }

    /// The active theme's accent and terminal background, the bottom of
    /// every session's appearance cascade.
    #[must_use]
    pub fn theme_base(&self) -> appearance::ThemeBase {
        self.sidebar.theme_base()
    }

    /// The accent session `session_id` resolves to, `0xRRGGBB`.
    #[must_use]
    pub fn session_accent(&self, session_id: &str) -> Option<u32> {
        self.sidebar.session_accents().get(session_id).copied()
    }

    /// The session the pane `pane_id` shows.
    #[must_use]
    pub fn pane_session(&self, pane_id: &str) -> Option<String> {
        Some(self.panes.get(pane_id)?.session()?.to_owned())
    }

    /// Saves the layout, re-applies every pane's resolved font and colours
    /// and redraws.
    fn after_font_change(&mut self, cx: &mut Context<Self>) {
        self.save_ui();
        self.apply_pane_fonts(true, cx);
        cx.notify();
    }

    /// Drops the font overrides and the sidebar folds of tabs the daemon no
    /// longer lists, once it has listed any: before the first full list
    /// nothing is known to be gone, so an update for one tab prunes nothing.
    fn prune_tab_font_sizes(&mut self) {
        if !self.tabs.is_loaded() {
            return;
        }
        let live: HashSet<&str> = self.tabs.tabs().iter().map(|tab| tab.id.as_str()).collect();
        let fonts = self.sidebar.prune_tab_font_sizes(&live);
        let folds = self.sidebar.prune_tab_folds(&live);
        if fonts || folds {
            self.save_ui();
        }
    }

    /// Drops the source-control pin and collapse state of `host`'s repos
    /// its registry snapshot no longer lists, saving when any went.
    fn prune_source_control(&mut self, host: &HostKey, repos: &[RepoEntry]) {
        if self.sidebar.prune_source_control(host, repos) {
            self.save_ui();
        }
    }

    /// A repo or workspace snapshot: a container's appearance is a level
    /// above the session's, so the panes' fonts follow it.
    fn on_containers_changed(&mut self, cx: &mut Context<Self>) {
        let own_change = self.settle_container_sends();
        self.apply_pane_fonts(own_change, cx);
        // A registry change regroups shells: one can gain a new SH or DIR
        // container whose folder has not been scanned.
        self.scan_unseen_cwd_paths();
    }

    /// The cursor shape pane `pane_id` renders.
    #[must_use]
    pub fn pane_cursor_shape(&self, pane_id: &str, cx: &App) -> Option<CursorShape> {
        let slot = self.panes.get(pane_id)?;
        Some(slot.view().read(cx).cursor_shape())
    }

    /// The window position of the centre of cell (`col`, `row`) in pane
    /// `pane_id`, as last laid out.
    #[must_use]
    pub fn pane_cell_center(
        &self,
        pane_id: &str,
        col: usize,
        row: usize,
        cx: &App,
    ) -> Option<Point<Pixels>> {
        self.panes
            .get(pane_id)?
            .view()
            .read(cx)
            .cell_center(col, row)
    }

    /// The command dots pane `pane_id` draws in its gutter: the finished
    /// commands whose prompt row is on screen, top first.
    #[must_use]
    pub fn pane_shell_records(&self, pane_id: &str, cx: &App) -> Vec<ShellDot> {
        self.panes
            .get(pane_id)
            .map_or_default(|slot| slot.view().read(cx).shell_dots())
    }

    /// The finished command the gutter dot at `index` of pane `pane_id`
    /// stands for, as its menu shows it.
    #[must_use]
    pub fn pane_shell_command(
        &self,
        pane_id: &str,
        index: usize,
        cx: &App,
    ) -> Option<ShellCommand> {
        self.panes
            .get(pane_id)?
            .view()
            .read(cx)
            .shell_command(index)
    }

    /// Whether pane `pane_id` draws a gutter for command dots.
    #[must_use]
    pub(crate) fn pane_shows_gutter(&self, pane_id: &str, cx: &App) -> bool {
        self.panes
            .get(pane_id)
            .is_some_and(|slot| slot.view().read(cx).shows_gutter())
    }

    /// The text of the link pane `pane_id` underlines: the one under the
    /// mouse while Ctrl is held.
    #[must_use]
    pub fn pane_hovered_link(&self, pane_id: &str, cx: &App) -> Option<String> {
        let slot = self.panes.get(pane_id)?;
        slot.view().read(cx).hovered_link().map(|link| link.text)
    }

    /// The texts of the links pane `pane_id` always underlines: its Linear
    /// issue links on screen.
    #[must_use]
    pub fn pane_underlined_links(&self, pane_id: &str, cx: &App) -> Vec<String> {
        let Some(slot) = self.panes.get(pane_id) else {
            return Vec::new();
        };
        slot.view()
            .read(cx)
            .underlined_issue_links()
            .into_iter()
            .map(|link| link.text)
            .collect()
    }

    /// The lines of the Linear card pane `pane_id` shows, top to bottom;
    /// `None` while it shows none.
    #[must_use]
    pub fn pane_linear_card(&self, pane_id: &str, cx: &App) -> Option<Vec<String>> {
        self.panes.get(pane_id)?.view().read(cx).linear_card_lines()
    }

    /// Ctrl went down or up. Modifier changes reach only the focused
    /// element's ancestors, so the root tells every pane, focused or not.
    fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_link_mode(event.modifiers.secondary(cx), window, cx);
    }

    /// Link mode goes on or off in every pane: each terminal's, and each
    /// transcript's underline at the pointer, with no pointer move needed.
    /// A press reaches only the panes drawn now, so a hidden one never
    /// takes the card; a release reaches every pane.
    fn set_link_mode(&mut self, on: bool, window: &Window, cx: &mut Context<Self>) {
        let drawn = self.drawn_pane_ids();
        for (pane_id, slot) in &self.panes {
            if on && !drawn.contains(pane_id) {
                continue;
            }
            slot.view()
                .update(cx, |pane, cx| pane.set_link_mode(on, cx));
        }
        self.transcript_link_mode(on, window, cx);
    }

    /// Writes the layout now; the pop-outs closed before a write that
    /// lands stay forgotten.
    fn save_ui(&mut self) {
        // Before This PC's layout arrives every pane looks closed.
        if self.tabs.is_loaded() {
            self.drop_closed_transcript_views();
        }
        let Some(dir) = &self.ui_dir else {
            return;
        };
        // Before the session list arrives every session looks ended.
        if self.sessions_loaded {
            self.sidebar.drop_ended_session_views(&HostKey::Local);
        }
        let remote: Vec<HostKey> = self
            .lists_since_welcome
            .iter()
            .filter(|host| {
                **host != HostKey::Local && self.conn_of(host).is_some_and(Connection::is_open)
            })
            .cloned()
            .collect();
        for host in &remote {
            self.sidebar.drop_ended_session_views(host);
        }
        // While Settings previews a look, the file keeps the saved one: it
        // is swapped in for the write and back out after, whatever the
        // write returns.
        if let Some(saved) = self.appearance_saved.as_mut() {
            self.sidebar.swap_appearance(saved);
        }
        let written = save_ui_state(dir, self.sidebar.ui_state());
        if let Some(saved) = self.appearance_saved.as_mut() {
            self.sidebar.swap_appearance(saved);
        }
        match written {
            Ok(()) => self.sidebar.popouts_written(),
            Err(err) => tracing::warn!("saving the sidebar layout: {err:#}"),
        }
    }

    /// Forgets how each pane neither an open tab nor an undo entry holds
    /// draws its transcript: a tab an undo entry can put back keeps the
    /// choices of its panes.
    fn drop_closed_transcript_views(&mut self) {
        let mut open: HashSet<String> = self
            .tabs
            .tabs()
            .iter()
            .filter_map(TabEntry::grid)
            .flat_map(tabs::collect_panes)
            .map(|pane| pane.id.to_owned())
            .collect();
        let undo_panes: HashSet<String> = self
            .undo_entries()
            .iter()
            .flat_map(|entry| &entry.snapshots)
            .filter_map(|snapshot| snapshot.tab.grid())
            .flat_map(tabs::collect_panes)
            .map(|pane| pane.id.to_owned())
            .collect();
        open.extend(undo_panes);
        self.sidebar
            .retain_transcript_views(|pane_id| open.contains(pane_id));
    }

    /// Whether Settings draws a look other than the saved one, which OK and
    /// Apply would save.
    fn appearance_previewed(&self) -> bool {
        self.appearance_saved
            .as_ref()
            .is_some_and(|saved| *saved != self.sidebar.look())
    }

    /// OK and Apply: the look drawn becomes the saved one, and is written.
    fn commit_appearance_preview(&mut self) {
        if self.appearance_previewed() {
            self.appearance_saved = Some(self.sidebar.look());
            self.save_ui();
        }
    }

    /// Settings is closing: the saved look draws again, as boot draws it.
    /// Nothing is written, since the file already holds it.
    fn revert_appearance_preview(&mut self, cx: &mut Context<Self>) {
        let Some(mut saved) = self.appearance_saved.take() else {
            return;
        };
        if saved == self.sidebar.look() {
            return;
        }
        self.sidebar.swap_appearance(&mut saved);
        let ui = self.sidebar.ui_state();
        fonts::set_ui_family(ui.ui_font_family.as_deref(), cx);
        fonts::set_ui_text_size(ui.ui_text_size, cx);
        fonts::set_ui_weight(ui.ui_font_weight, cx);
        let theme = theme_store::resolve_selection(self.themes_dir.as_deref(), ui.theme.as_deref());
        ui_theme::set_theme(theme, cx);
        self.sidebar
            .set_theme_base(appearance::ThemeBase::of(&theme));
        self.apply_pane_fonts(true, cx);
        cx.refresh_windows();
    }

    /// A theme file `id` is gone: a saved look that names it falls to the
    /// default theme, written now so `native-ui.json` never names it.
    fn forget_saved_theme(&mut self, id: &str) {
        let named = self
            .appearance_saved
            .as_ref()
            .is_some_and(|saved| saved.theme.as_deref() == Some(id));
        if named && let Some(saved) = self.appearance_saved.as_mut() {
            saved.theme = Some(theme_store::DEFAULT_ID.to_owned());
            self.save_ui();
        }
    }

    /// Writes the layout at most once per [`UI_SAVE_DEBOUNCE`] while tab
    /// font steps or window moves keep coming, so a held key or a drag does
    /// not rewrite the file for every step; the save that fires writes the
    /// layout as it then stands.
    fn schedule_ui_save(&mut self, cx: &mut Context<Self>) {
        if self.ui_save_deadline.is_some() {
            return;
        }
        let deadline = (self.now)() + UI_SAVE_DEBOUNCE;
        self.ui_save_deadline = Some(deadline);
        self.arm_ui_save(deadline, cx);
    }

    /// Arms the timer for the rest of the wait for the pending save.
    fn arm_ui_save(&mut self, deadline: Instant, cx: &mut Context<Self>) {
        let delay = deadline.saturating_duration_since((self.now)());
        self.ui_save_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            // Fails only when the view is gone, and the save with it.
            this.update(cx, Self::tick_ui_save).ok();
        }));
    }

    /// The save timer fired: write once the debounce has passed by the
    /// clock, which may lag the timer, else wait out the rest.
    fn tick_ui_save(&mut self, cx: &mut Context<Self>) {
        let Some(deadline) = self.ui_save_deadline else {
            return;
        };
        if deadline > (self.now)() {
            self.arm_ui_save(deadline, cx);
        } else {
            self.flush_ui_save();
        }
    }

    /// Writes a pending save now, as the quit path must before the app goes.
    fn flush_ui_save(&mut self) {
        if self.ui_save_deadline.take().is_some() {
            self.ui_save_timer = None;
            self.save_ui();
        }
    }

    /// Schedules the automatic grids' re-pick after
    /// [`AUTO_GRID_RESIZE_DEBOUNCE`], when a tab is automatic at all;
    /// `watch_window`'s `observe_window_bounds` calls this. Every resize during
    /// the wait replaces the timer, so a drag settles as one re-pick; the timer
    /// reads the aspect then, since the pane area recorded by the frame before
    /// this callback is the size the window just left.
    pub fn schedule_auto_grid_resend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.tabs().iter().any(is_auto_grid) {
            return;
        }
        self.auto_grid_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(AUTO_GRID_RESIZE_DEBOUNCE)
                .await;
            // Fails only when the view is gone or this task's window has closed,
            // and the re-pick with it.
            Self::update_in_task_window(&this, cx, |this, _window, _cx| {
                let aspect = this.pane_area_aspect();
                this.auto_grid_resends_at(aspect);
            })
            .ok();
        }));
    }

    /// The debounced automatic-grid re-send, run now for a pane area `aspect`
    /// wide per unit of height: one `RearrangeTab` per automatic tab whose
    /// stored aspect is not that one, returning how many were sent. The timer
    /// above runs it with the measured aspect; a spec calls it directly.
    pub fn auto_grid_resends_at(&mut self, aspect: f32) -> usize {
        let resends = auto_grid_resends(self.tabs.tabs(), aspect);
        for (tab_id, layout) in &resends {
            self.send_to(
                &HostKey::Local,
                ClientMessage::RearrangeTab {
                    tab_id: tab_id.clone(),
                    layout: *layout,
                },
            );
        }
        resends.len()
    }

    /// Hide or show the sidebar; hiding it hands the keyboard back to the
    /// active tab's focused pane, since the sidebar may have held it.
    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_shell_menu(window, cx);
        self.close_more_menu(window, cx);
        self.close_sc_picker(window, cx);
        self.close_sc_file_menu(window, cx);
        self.close_container_menu(window, cx);
        self.close_dispatch_menu(window, cx);
        self.sidebar.toggle_sidebar();
        // The fold always gives the panes a new width.
        self.mark_active_panes_resized(cx);
        // The Stop all chip and the container rows live only in the sessions
        // panel, so a fold takes any arm and the row focus and hover with
        // it.
        if self.sidebar.is_collapsed() {
            self.detached_stop_all.disarm();
            self.row_focus = None;
            self.hovered_container = None;
        }
        self.drag = None;
        self.save_ui();
        if self.sidebar.is_collapsed() {
            self.focus_active_pane(window, cx);
        } else {
            self.seed_history();
        }
        self.arm_needs_you_repaint(cx);
        cx.notify();
    }

    fn toggle_container(&mut self, key: &str) {
        self.sidebar.toggle_container(key);
        self.save_ui();
    }

    /// Folds or unfolds the rows nested under `host`'s session `id`.
    fn toggle_session_fold(&mut self, host: &HostKey, id: &str, cx: &mut Context<Self>) {
        self.sidebar.toggle_session_fold(host, id);
        self.save_ui();
        cx.notify();
    }

    /// Folds every session's nested rows when any is open, else unfolds
    /// them all; a host's and a container's fold stay as they are.
    pub(crate) fn fold_all_sessions(&mut self, cx: &mut Context<Self>) {
        let states = session_fold_states(&self.sidebar_containers());
        let Some(collapse) = fold_all_target(&states) else {
            return;
        };
        let keys: Vec<String> = states.into_iter().map(|(key, _)| key).collect();
        self.sidebar.set_session_folds(&keys, collapse);
        self.save_ui();
        cx.notify();
    }

    /// Focuses a container row, so the sidebar's keys fold it and the ring
    /// follows it.
    /// Moving the focus to another row drops the preselected target.
    pub fn focus_container_row(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.row_focus.as_deref() != Some(key) {
            self.preselected_target = None;
        }
        self.row_focus = Some(key.to_owned());
        self.sidebar_focus.focus(window, cx);
        cx.notify();
    }

    /// Sets whether the pointer counts as in the window, in place of the
    /// platform's answer; `None` asks the platform again.
    pub fn set_window_hover_override(&mut self, hovered: Option<bool>, cx: &mut Context<Self>) {
        self.window_hover_override = hovered;
        cx.notify();
    }

    /// Records the container row under the pointer, redrawing only when the
    /// row changes.
    pub(crate) fn set_hovered_container(&mut self, key: &str, over: bool, cx: &mut Context<Self>) {
        let next = if over {
            Some(key.to_owned())
        } else if self.hovered_container.as_deref() == Some(key) {
            None
        } else {
            self.hovered_container.clone()
        };
        if next != self.hovered_container {
            self.hovered_container = next;
            cx.notify();
        }
    }

    /// The ▶ or a double-click on `host`'s repo or workspace row: replay its
    /// last launch on that host, or open the spawn dialog when there is
    /// nothing to replay. A second gesture for the same target inside the
    /// double-click interval is the same gesture, so it launches nothing; a
    /// spec also calls this where a modal covers the row.
    pub fn launch_last_row(
        &mut self,
        host: &HostKey,
        container: launch_last::Container<'_>,
        placement: launch_last::Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gesture_target = match container {
            launch_last::Container::Repo(id) => SuggestTarget::Repo {
                repo_id: id.to_owned(),
            },
            launch_last::Container::Workspace(id) => SuggestTarget::Workspace {
                workspace_id: id.to_owned(),
            },
        };
        if !self
            .launch_last
            .note_activation(host, &gesture_target, (self.now)())
        {
            return;
        }
        let host = host.clone();
        let Some(config) = self.sidebar.last_spawn_config(&host, container) else {
            let target = match container {
                launch_last::Container::Repo(id) => Target::repo(&host, id),
                launch_last::Container::Workspace(id) => Target::workspace(&host, id),
            };
            let lock = Lock::for_target(target);
            if lock
                .unregistered(
                    self.sidebar.repos_of(&host),
                    self.sidebar.workspaces_of(&host),
                )
                .is_none()
            {
                self.open_spawn_dialog(
                    SpawnEntry::Locked {
                        lock,
                        preselect: None,
                    },
                    window,
                    cx,
                );
            }
            return;
        };
        if config.mode == SessionMode::Headless {
            self.push_toast(ToastKind::Warning, HEADLESS_UNSUPPORTED_TIP, None, cx);
            return;
        }
        if Target::from_spawn(&host, &config.target).is_none() {
            return;
        }
        let placement = self.launch_last_placement(placement);
        if let Some(target) = launch_last::suggestion_target(&config, self.sidebar.repos_of(&host))
        {
            let (generation, request_id) =
                self.launch_last.begin(config, placement, target.clone());
            self.send_to(
                &host,
                ClientMessage::SuggestBranchName {
                    target,
                    request_id: Some(request_id),
                },
            );
            Self::arm_launch_last_timeout(generation, cx);
            return;
        }
        let request = launch_last::replay_request(&config, self.sidebar.repos_of(&host), None);
        let open_in = placement.open_in();
        self.spawn_on(&host, request, open_in, cx);
    }

    /// The placement a click resolved, with the tab on screen read now.
    fn launch_last_placement(&self, placement: launch_last::Placement) -> launch_last::Placement {
        match placement {
            launch_last::Placement::CurrentTab => {
                let tabs =
                    spawn_form::TabChoices::from_tabs(self.tabs.tabs(), self.tabs.active_id());
                launch_last::Placement::from_open_in(spawn_form::current_tab_open_in(&tabs))
            }
            placement => placement,
        }
    }

    /// Arms the branch wait's deadline: past it, nothing is spawned and a
    /// toast says why. A later click replaces the wait, and its timer with
    /// it.
    fn arm_launch_last_timeout(generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(spawn_form::SUGGESTION_TIMEOUT)
                .await;
            // Fails only when the view is gone, and the wait with it.
            this.update(cx, |this, cx| this.launch_last_expired(generation, cx))
                .ok();
        })
        .detach();
    }

    /// The branch wait expired without a reply: the launch is dropped and a
    /// toast names the failure.
    fn launch_last_expired(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.launch_last.expire(generation).is_none() {
            return;
        }
        self.push_toast(
            ToastKind::Error,
            LAUNCH_LAST_TIMEOUT_TITLE,
            Some(LAUNCH_LAST_TIMEOUT_DETAIL.to_owned()),
            cx,
        );
    }

    /// A branch-name reply for the launch-last wait: the spawn goes out with
    /// the fresh name. Only the reply echoing the wait's own `request_id`
    /// finishes it, so the spawn dialog's suggestion does not.
    fn on_launch_last_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) {
        let DaemonMessage::BranchNameSuggestion {
            target,
            name,
            request_id,
        } = msg
        else {
            return;
        };
        let Some(pending) = self.launch_last.take_match(target, request_id.as_deref()) else {
            return;
        };
        // The name just went to this launch, so a spawn dialog opened later
        // must not prefill it as free.
        if let Some(target) = Target::from_suggest(host, target) {
            self.branch_cache.remove(&target);
        }
        let request = launch_last::replay_request(
            &pending.config,
            self.sidebar.repos_of(host),
            Some(name.clone()),
        );
        let open_in = pending.placement.open_in();
        self.spawn_on(host, request, open_in, cx);
    }

    /// Drops the row focus when its container is no longer listed.
    fn prune_container_row_focus(&mut self) {
        let Some(key) = self.row_focus.as_deref() else {
            return;
        };
        if !self.sidebar_containers().iter().any(|c| c.key == key) {
            self.row_focus = None;
        }
    }

    /// Drops the preselected target once its repo or workspace leaves its
    /// host's registry.
    fn prune_preselected_target(&mut self) {
        let registered = match &self.preselected_target {
            None => return,
            Some(Target::Repo { host, id }) => {
                self.sidebar.repos_of(host).iter().any(|r| &r.id == id)
            }
            Some(Target::Workspace { host, id }) => {
                self.sidebar.workspaces_of(host).iter().any(|w| &w.id == id)
            }
        };
        if !registered {
            self.preselected_target = None;
        }
    }

    /// Records the active tab and its focused pane as the latest focus,
    /// dropping the records of closed tabs.
    fn record_active_focus(&mut self) {
        let live: HashSet<&str> = self.tabs.tabs().iter().map(|t| t.id.as_str()).collect();
        self.focus_history.prune(&live);
        if let Some(tab_id) = self.tabs.active_id() {
            let pane_id = self.tabs.focused_pane(tab_id);
            self.focus_history.record(tab_id, pane_id.as_deref());
        }
    }

    /// The jump palette's entries in their empty-query order
    /// ([`quick_jump::build_entries`]).
    #[must_use]
    pub fn quick_jump_entries(&self) -> Vec<quick_jump::Entry> {
        let local_name = self.host_name(&HostKey::Local);
        let hosts = self
            .connected_hosts()
            .into_iter()
            .map(|host| quick_jump::HostInput {
                name: self.host_name(&host),
                online: self
                    .conn_of(&host)
                    .is_some_and(crate::connection::Connection::is_open),
                host,
            })
            .collect();
        let inputs = quick_jump::JumpInputs {
            panes: self.jump_panes(),
            tabs: self
                .tabs
                .tabs()
                .iter()
                .map(|tab| quick_jump::TabInput {
                    id: tab.id.clone(),
                    label: crate::tab_bar::pill_label(
                        tab,
                        &self.sidebar.tab_display_name(tab, self.tabs.tabs()),
                    ),
                    host_name: local_name.clone(),
                })
                .collect(),
            sessions: self.jump_sessions(),
            containers: self
                .sidebar
                .containers()
                .into_iter()
                .map(|c| quick_jump::ContainerInput {
                    host_name: self.host_name(&c.host),
                    host: c.host,
                    key: c.key,
                    id: c.id,
                    kind: c.kind,
                    plain: c.plain,
                    name: c.name,
                })
                .collect(),
            hosts,
        };
        quick_jump::build_entries(&inputs, &self.focus_history)
    }

    /// The label `host`'s session `id` shows in the sidebar; its id when
    /// the host does not list it.
    fn jump_label(&self, host: &HostKey, id: &str) -> String {
        self.sidebar.session_on(host, id).map_or_else(
            || id.to_owned(),
            |s| crate::sidebar::display_label(s, self.sidebar.label_agents(host)),
        )
    }

    /// Every pane of every tab, with its session's label.
    fn jump_panes(&self) -> Vec<quick_jump::PaneInput> {
        self.tabs
            .bindings()
            .into_iter()
            .map(|b| quick_jump::PaneInput {
                label: b
                    .session_id
                    .as_deref()
                    .map_or_default(|id| self.jump_label(&b.host, id)),
                host_name: self.host_name(&b.host),
                tab_id: b.tab_id,
                pane_id: b.pane_id,
                host: b.host,
                session_id: b.session_id,
            })
            .collect()
    }

    /// Every host's sessions in sidebar order, with their labels.
    fn jump_sessions(&self) -> Vec<quick_jump::SessionInput> {
        self.sidebar
            .sessions_by_host()
            .into_iter()
            .flat_map(|(host, sessions)| {
                sessions.iter().map(move |s| quick_jump::SessionInput {
                    label: crate::sidebar::display_label(s, self.sidebar.label_agents(&host)),
                    host_name: self.host_name(&host),
                    host: host.clone(),
                    id: s.id.clone(),
                    can_attach: can_attach(s),
                })
            })
            .collect()
    }

    /// Performs a jump palette entry's Enter.
    pub fn jump_to(
        &mut self,
        action: quick_jump::JumpAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            quick_jump::JumpAction::FocusPane {
                tab_id, pane_id, ..
            } => self.jump_to_pane(&tab_id, &pane_id, window, cx),
            quick_jump::JumpAction::ShowTab { tab_id } => self.show_tab(&tab_id, window, cx),
            quick_jump::JumpAction::ShowSession { host, id } => {
                self.select_session_on(&host, &id, window, cx);
            }
            quick_jump::JumpAction::SelectContainer {
                host,
                key,
                kind,
                id,
            } => {
                self.jump_to_container(&host, &key, kind, &id, window, cx);
            }
            quick_jump::JumpAction::OpenShell { host } => self.quick_shell_on(&host, cx),
            quick_jump::JumpAction::UnbindHost { host } => self.unbind_host(&host),
            quick_jump::JumpAction::RebindHost { host } => self.open_host_rebind(&host, window, cx),
        }
    }

    /// Shows `tab_id` with exactly pane `pane_id` focused; the window of a
    /// popped pane or a popped tab comes to the front instead.
    fn jump_to_pane(
        &mut self,
        tab_id: &str,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.tab(tab_id).is_none() {
            return;
        }
        if let Some(key) = self.popouts.popped_key(pane_id).cloned() {
            self.focus_history.record(tab_id, Some(pane_id));
            self.activate_popout(&key, cx);
            cx.notify();
            return;
        }
        if self.is_tab_popped(tab_id) {
            self.set_focused_pane(tab_id, pane_id, cx);
            self.focus_history.record(tab_id, Some(pane_id));
            self.update_pane_roles(cx);
            self.activate_popout(
                &PopoutKey::Tab {
                    tab_id: tab_id.to_owned(),
                },
                cx,
            );
        } else {
            self.tabs.focus_pane(tab_id, pane_id);
            self.after_tabs_change(window, cx);
        }
        cx.notify();
    }

    /// Reveals container `key`'s row, gives it the sidebar's keyboard focus,
    /// scrolls it into view and, for a repo or workspace, makes it the
    /// preselected target.
    fn jump_to_container(
        &mut self,
        host: &HostKey,
        key: &str,
        kind: ContainerKind,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_container_row(host, key, window, cx);
        self.focus_container_row(key, window, cx);
        self.preselected_target = match kind {
            ContainerKind::Repo => Some(Target::repo(host, id)),
            ContainerKind::Workspace => Some(Target::workspace(host, id)),
            _ => None,
        };
        self.sidebar_reveal = Some(key.to_owned());
        cx.notify();
    }

    /// Makes container `key`'s row drawn, each change only when the row
    /// needs it and as the matching click makes it: the sessions panel
    /// shown, the repos view, `host`'s header unfolded, the All filter.
    fn reveal_container_row(
        &mut self,
        host: &HostKey,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.is_collapsed() || self.shown_activity() != Activity::Sessions {
            self.show_sessions_panel(window, cx);
        }
        if self.sidebar.sidebar_view() != SidebarView::Repos {
            self.set_sidebar_view(SidebarView::Repos, cx);
        }
        let folded = self
            .sidebar
            .host_groups()
            .iter()
            .any(|group| group.host == *host && group.collapsed);
        if folded && self.sidebar.expand_host(host) {
            self.save_ui();
        }
        if self.sidebar.repo_filter() == RepoFilter::Active
            && !self.sidebar_containers().iter().any(|c| c.key == key)
        {
            self.set_repo_filter(RepoFilter::All, cx);
        }
    }

    /// A session click (a sidebar leaf, a Needs You row): clears the Select
    /// launched marks and shows the session; see [`Self::show_session`].
    fn select_session(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host_of_session(id);
        self.select_session_on(&host, id, window, cx);
    }

    /// A click on `host`'s session `id` (a sidebar leaf, a Needs You row):
    /// see [`Self::select_session`]; another host's session of the same id
    /// is left alone.
    pub(crate) fn select_session_on(
        &mut self,
        host: &HostKey,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.launched_highlight.clear();
        self.preselected_target = None;
        self.show_session_on(host, id, window, cx);
    }

    /// Shows the pane holding `host`'s session `id`, or places the session
    /// when no pane shows it. A session without a terminal only has its
    /// attention and its unseen turn cleared.
    fn show_session_on(
        &mut self,
        host: &HostKey,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.clear_attention_on(host, id);
        self.mark_session_seen(Some(host), id, cx);
        let shown = SessionRef::new(host.clone(), id);
        if let Some(key) = self
            .popouts
            .showing_session(&shown, self.tabs.tabs())
            .cloned()
        {
            // Its pane draws in a pop-out: that window comes to the front.
            self.activate_popout(&key, cx);
        } else if let Some((tab_id, pane_id)) =
            find_tab_containing_session(self.tabs.tabs(), &shown)
        {
            if self.is_tab_popped(&tab_id) {
                // Its tab draws in a pop-out: the pane takes its tab's focus
                // and that window comes to the front, whichever tab the main
                // window shows.
                self.tabs.set_focused(&tab_id, &pane_id);
                self.update_pane_roles(cx);
                self.activate_popout(&PopoutKey::Tab { tab_id }, cx);
            } else {
                self.tabs.focus_pane(&tab_id, &pane_id);
                self.after_tabs_change(window, cx);
            }
        } else if let Some(session) = self
            .sidebar
            .session_on(host, id)
            .filter(|s| can_attach(s))
            .cloned()
        {
            self.place_session(host, &session, window, cx);
        }
        self.dismiss_skipped_toasts(window.is_window_active(), cx);
        cx.notify();
    }

    /// A click on `host`'s dispatch run `run_id`: focuses the pane that
    /// already follows it, else asks This PC's daemon for a tab that does.
    /// The layout lives on This PC, so the request goes there while the tab
    /// names the run's host.
    pub(crate) fn open_dispatch_run(
        &mut self,
        host: &HostKey,
        run_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = find_tab_following(self.tabs.tabs(), host, run_id);
        let follow = PaneFollow::DispatchRun {
            run_id: run_id.to_owned(),
        };
        self.open_followed(host, found, follow, window, cx);
    }

    /// A click on `host`'s subagent `agent_id` of session `session_id`:
    /// focuses the pane that already follows it, else asks This PC's daemon
    /// for a tab that does, as [`Self::open_dispatch_run`] does for a run.
    pub(crate) fn open_subagent(
        &mut self,
        host: &HostKey,
        session_id: &str,
        agent_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = find_tab_following_subagent(self.tabs.tabs(), host, session_id, agent_id);
        let follow = PaneFollow::Subagent {
            session_id: session_id.to_owned(),
            agent_id: agent_id.to_owned(),
        };
        self.open_followed(host, found, follow, window, cx);
    }

    /// A click on `host`'s subagent `agent_id` of dispatch run `run_id`:
    /// focuses the pane that already follows it, else asks This PC's daemon
    /// for a tab that does, as [`Self::open_dispatch_run`] does for a run.
    pub(crate) fn open_run_subagent(
        &mut self,
        host: &HostKey,
        run_id: &str,
        agent_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = find_tab_following_run_subagent(self.tabs.tabs(), host, run_id, agent_id);
        let follow = PaneFollow::RunSubagent {
            run_id: run_id.to_owned(),
            agent_id: agent_id.to_owned(),
        };
        self.open_followed(host, found, follow, window, cx);
    }

    /// Focuses `found`, the tab and pane already following what `follow`
    /// names on `host`, popped-out tab included; without one, asks This
    /// PC's daemon, where the layout lives, for a tab whose pane follows it
    /// and names `host`.
    fn open_followed(
        &mut self,
        host: &HostKey,
        found: Option<(String, String)>,
        follow: PaneFollow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.launched_highlight.clear();
        self.preselected_target = None;
        if let Some((tab_id, pane_id)) = found {
            if self.is_tab_popped(&tab_id) {
                self.tabs.set_focused(&tab_id, &pane_id);
                self.update_pane_roles(cx);
                self.activate_popout(&PopoutKey::Tab { tab_id }, cx);
            } else {
                self.tabs.focus_pane(&tab_id, &pane_id);
                self.after_tabs_change(window, cx);
            }
        } else {
            let request_id = new_request_id();
            self.tabs.arm_create(&request_id);
            let msg = ClientMessage::CreateTab {
                name: None,
                initial_session_id: None,
                host: host.wire().map(str::to_owned),
                request_id: Some(request_id),
                follow: Some(follow),
            };
            self.tabs.note_layout_request(&msg);
            self.send_to(&HostKey::Local, msg);
        }
        cx.notify();
    }

    /// Sends the session to where smart placement puts it. A filled empty
    /// pane is focused now; a new pane or tab takes focus when the daemon's
    /// update arrives. The placement names `host`, the session's host, and
    /// goes to This PC.
    pub(crate) fn place_session(
        &mut self,
        host: &HostKey,
        session: &SessionSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placement = self.tabs.place(
            HostedSession::new(host, session),
            &self.sidebar.sessions_by_host(),
        );
        let request_id = match &placement {
            Placement::NewTab => {
                let request_id = new_request_id();
                self.tabs.arm_create(&request_id);
                Some(request_id)
            }
            Placement::Pane {
                tab_id,
                target: PaneTarget::Replace { pane_id },
            } => {
                self.tabs.focus_pane(tab_id, pane_id);
                self.after_tabs_change(window, cx);
                None
            }
            Placement::Pane { .. } => None,
        };
        let msg = placement.message(host, &session.id, request_id);
        // The message arms the bind, so the pane the session lands in claims
        // its size at once instead of keeping its old viewport: a new tab or
        // a split by its request id, a replaced session by its pane.
        if let Some(target) = tabs::bind_target(&msg) {
            self.tabs
                .arm_bind(&SessionRef::new(host.clone(), session.id.clone()), target);
        }
        self.tabs.note_layout_request(&msg);
        self.send_to(&HostKey::Local, msg);
    }

    /// Focuses the wanted session once, when the layout and the session list
    /// of its host are both in.
    fn try_wanted_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_loaded() {
            return;
        }
        let Some((host, id)) = self.wanted_session.clone() else {
            return;
        };
        if !self.host_sessions_loaded(&host) {
            return;
        }
        self.wanted_session = None;
        if self.sidebar.session_on(&host, &id).is_none() {
            self.status = format!("session {id} not found");
            return;
        }
        self.show_session_on(&host, &id, window, cx);
    }

    /// Whether `host`'s session list has arrived: this PC's, or a remote
    /// host's first list.
    fn host_sessions_loaded(&self, host: &HostKey) -> bool {
        match host {
            HostKey::Local => self.sessions_loaded,
            HostKey::Remote(_) => self.remote_lists_in.contains(host),
        }
    }

    /// Reopens the pop-outs saved at the last quit, once per launch, the
    /// first time the boot target's layout and session list are both in,
    /// always for the main window, whichever window's change got here. A
    /// reconnect later in the launch reopens nothing.
    fn try_restore_popouts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popout_restore != PopoutRestore::Waiting
            || !(self.tabs.is_loaded() && self.sessions_loaded)
        {
            return;
        }
        self.popout_restore = PopoutRestore::Done;
        if self.is_main_window(window) {
            self.restore_popouts(window, cx);
        } else {
            Self::in_window(self.layouts.main(), cx, Self::restore_popouts);
        }
    }

    /// Opens each saved pop-out not already open through the normal open
    /// path, in saved order, at its saved place and behind the main window
    /// (`window`), a moved pane under its new tab. The saved list becomes
    /// every pop-out then open, in open order; one that did not open is
    /// dropped. The main window comes back to the front only if it was
    /// there when this began.
    fn restore_popouts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let main_was_active = window.is_window_active();
        let earlier = self.sidebar.take_saved_popouts();
        let minimized = std::mem::take(&mut self.popouts_to_minimize);
        let returning = earlier
            .iter()
            .map(|entry| ReturningPopout {
                minimized: minimized.contains(&entry.key),
                saved: self.followed_popout(entry),
            })
            .collect();
        let (now, awaiting) = self.split_awaited_popouts(returning);
        let reopened = self.reopen_saved_popouts(now, window, cx);
        let restored = self.sidebar.take_saved_popouts();
        let mut kept = self.open_popouts_saved(&[restored, earlier.clone()].concat());
        kept.extend(awaiting.iter().map(|entry| entry.saved.clone()));
        if kept != earlier {
            self.schedule_ui_save(cx);
        }
        self.sidebar.set_saved_popouts(kept);
        self.popouts_awaiting_hosts = awaiting;
        if reopened && main_was_active && !offscreen::requested() {
            // Each pop-out window opens deferred; this runs after them.
            let main = window.window_handle();
            cx.defer(move |cx| {
                if let Err(err) = main.update(cx, |_, window, _| window.activate_window()) {
                    tracing::debug!("the main window closed as pop-outs reopened: {err:#}");
                }
            });
        }
    }

    /// Opens each of `returning` not already open; one that cannot open is
    /// logged and passed over. Returns whether any opened.
    fn reopen_saved_popouts(
        &mut self,
        returning: Vec<ReturningPopout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (mut tried, mut reopened) = (0_usize, 0_usize);
        for ReturningPopout { saved, minimized } in returning {
            if self.popouts.is_open(&saved.key) {
                continue;
            }
            tried += 1;
            let key = saved.key;
            if self.popout_pane_forgotten(&key) {
                tracing::info!(?key, "a saved pop-out's pane is gone or being forgotten");
                continue;
            }
            let place = PopoutPlace::Restored {
                window: saved.window,
                minimized,
            };
            if self.open_popout_at(key.clone(), &place, window, cx) == OpenOutcome::Opened {
                reopened += 1;
            } else {
                tracing::info!(?key, "a saved pop-out could not reopen; dropped");
            }
        }
        let dropped = tried - reopened;
        if dropped > 0 {
            tracing::info!(reopened, dropped, "saved pop-outs dropped at launch");
        }
        reopened > 0
    }

    /// Splits the saved pop-outs into those the restore tries now and those
    /// that wait for the session lists of the remote hosts they show (a
    /// session key's own, a pane's or a tab's from the layout) that the
    /// window holds; a host it does not hold is not waited for. A session
    /// pop-out of a host the window let go that has a rehost target is
    /// first keyed on that target; one of a remote host the window holds no
    /// connection to and that never listed is dropped.
    fn split_awaited_popouts(
        &self,
        returning: Vec<ReturningPopout>,
    ) -> (Vec<ReturningPopout>, Vec<ReturningPopout>) {
        let (mut now, mut awaiting) = (Vec::new(), Vec::new());
        for mut returning in returning {
            let entry = &mut returning.saved;
            if let Some(key) = self.rehosted_session_key(&entry.key) {
                tracing::info!(from = ?entry.key, to = ?key, "a saved pop-out follows its session to the host that reaches its daemon");
                entry.key = key;
            }
            let host = entry.key.host();
            let host_gone = matches!(entry.key, PopoutKey::Session { .. })
                && host != HostKey::Local
                && !self.remote_lists_in.contains(&host)
                && self.hosts.get(&host).is_none();
            if host_gone {
                tracing::info!(key = ?entry.key, "a saved pop-out's host is not connected; dropped");
            } else if self.unlisted_hosts(&entry.key).is_empty() {
                now.push(returning);
            } else {
                awaiting.push(returning);
            }
        }
        (now, awaiting)
    }

    /// The remote hosts `key` shows sessions of (a session key's own, a
    /// pane's or a tab's from the layout) that the window holds and that
    /// have sent no session list yet.
    fn unlisted_hosts(&self, key: &PopoutKey) -> Vec<HostKey> {
        let named = match key {
            PopoutKey::Session { .. } => vec![key.host()],
            PopoutKey::Pane { .. } | PopoutKey::Tab { .. } => key.hosts(self.tabs.tabs()),
        };
        named
            .into_iter()
            .filter(|host| {
                *host != HostKey::Local
                    && !self.remote_lists_in.contains(host)
                    && self.hosts.get(host).is_some()
            })
            .collect()
    }

    /// Whether `key` is a pane pop-out whose pane is in no tab, whose remote
    /// host has listed since its latest `Welcome` without the pane's
    /// session, or whose session a forget of its panes is on its way for:
    /// restoring it would open a window the pane's forget closes again,
    /// whatever This PC's state. A listed successor keeps a pane from
    /// counting as unlisted: it is rebound rather than forgotten.
    fn popout_pane_forgotten(&self, key: &PopoutKey) -> bool {
        let PopoutKey::Pane { tab_id, pane_id } = key else {
            return false;
        };
        let Some(grid) = self.tabs.tab(tab_id).and_then(TabEntry::grid) else {
            return true;
        };
        let Some(pane) = tabs::collect_panes(grid)
            .into_iter()
            .find(|pane| pane.id == pane_id)
        else {
            return true;
        };
        let Some(id) = pane.session else {
            return false;
        };
        let unlisted = pane.host != HostKey::Local
            && self.listed_since_welcome(&pane.host)
            && self.successor_of(&pane.host, id).is_none()
            && !self
                .sidebar
                .sessions_of(&pane.host)
                .iter()
                .any(|session| session.id == id);
        unlisted || self.forget_in_flight(&SessionRef::new(pane.host.clone(), id))
    }

    /// `entry` as it stands in the layout now: a pane pop-out whose pane
    /// moved to another tab is keyed under that tab.
    fn followed_popout(&self, entry: &SavedPopout) -> SavedPopout {
        popouts::follow_saved_moves(vec![entry.clone()], self.tabs.tabs())
            .pop()
            .unwrap_or_else(|| entry.clone())
    }

    /// A remote host's session list arrived: the saved pop-outs no longer
    /// waiting for any host's list reopen in the main window, and one whose
    /// content is gone is dropped.
    fn restore_awaited_popouts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.popouts_awaiting_hosts.iter().any(|entry| {
            self.unlisted_hosts(&self.followed_popout(&entry.saved).key)
                .is_empty()
        }) {
            return;
        }
        if self.is_main_window(window) {
            self.reopen_awaited_popouts(window, cx);
        } else {
            Self::in_window(self.layouts.main(), cx, Self::reopen_awaited_popouts);
        }
    }

    /// Reopens each awaited pop-out whose hosts, read under its current key
    /// (a moved pane under its new tab, a session of a host the window let
    /// go on that host's rehost target, saved so), have all listed; a pane
    /// pop-out whose pane is gone or being forgotten, or one that does not
    /// open, is dropped and un-saved.
    fn reopen_awaited_popouts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (due, mut changed) = self.take_due_popouts();
        for (was, entry) in due {
            changed |= self.reopen_due_popout(&was, entry, window, cx);
        }
        if changed {
            self.schedule_ui_save(cx);
        }
    }

    /// Takes from the awaited pop-outs those whose hosts have all listed,
    /// each as the key it is saved with and as it stands in the layout now,
    /// and says whether the saved list changed: a session of a host the
    /// window let go is saved on that host's rehost target.
    fn take_due_popouts(&mut self) -> (Vec<(PopoutKey, ReturningPopout)>, bool) {
        let awaiting = std::mem::take(&mut self.popouts_awaiting_hosts);
        let (mut due, mut rest) = (Vec::new(), Vec::new());
        let mut changed = false;
        for mut was in awaiting {
            if let Some(key) = self.rehosted_session_key(&was.saved.key) {
                tracing::info!(from = ?was.saved.key, to = ?key, "a saved pop-out follows its session to the host that reaches its daemon");
                changed |= self.sidebar.rekey_saved_popout(
                    &was.saved.key,
                    key.clone(),
                    SavedKeyClash::KeepExisting,
                );
                was.saved.key = key;
            }
            let entry = ReturningPopout {
                saved: self.followed_popout(&was.saved),
                minimized: was.minimized,
            };
            if self.unlisted_hosts(&entry.saved.key).is_empty() {
                due.push((was.saved.key, entry));
            } else {
                rest.push(was);
            }
        }
        self.popouts_awaiting_hosts = rest;
        (due, changed)
    }

    /// Reopens `entry`, saved as `was`, or drops and un-saves it; returns
    /// whether the saved list changed.
    fn reopen_due_popout(
        &mut self,
        was: &PopoutKey,
        entry: ReturningPopout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ReturningPopout { saved, minimized } = entry;
        let key = saved.key;
        let changed = key != *was && self.sidebar.forget_saved_popout(was);
        if self.popouts.is_open(&key) {
            return changed;
        }
        if self.popout_pane_forgotten(&key) {
            tracing::info!(
                ?key,
                "a saved pop-out's pane is gone or being forgotten; dropped"
            );
            return self.sidebar.forget_saved_popout(&key) || changed;
        }
        let place = PopoutPlace::Restored {
            window: saved.window,
            minimized,
        };
        if self.open_popout_at(key.clone(), &place, window, cx) == OpenOutcome::Opened {
            return changed;
        }
        tracing::info!(
            ?key,
            "a saved pop-out's session is not on its host; dropped"
        );
        self.sidebar.forget_saved_popout(&key) || changed
    }

    /// The open pop-outs as the saved list keeps them, in open order, each
    /// with the window place of its first entry in `known`, else none.
    fn open_popouts_saved(&self, known: &[SavedPopout]) -> Vec<SavedPopout> {
        self.popouts
            .keys()
            .iter()
            .map(|key| SavedPopout {
                key: key.clone(),
                window: known
                    .iter()
                    .find(|saved| saved.key == *key)
                    .and_then(|saved| saved.window.clone()),
            })
            .collect()
    }

    /// After the restore was skipped for a target switch, the first pop-out
    /// to open or close here replaces the saved list with the pop-outs then
    /// open; returns whether it did.
    fn adopt_open_popouts(&mut self) -> bool {
        if self.popout_restore != PopoutRestore::Skipped {
            return false;
        }
        self.popout_restore = PopoutRestore::Done;
        let known = self.sidebar.take_saved_popouts();
        let open = self.open_popouts_saved(&known);
        self.sidebar.set_saved_popouts(open);
        true
    }

    /// A quit is starting or the main window was asked to close: the
    /// pop-outs whose windows closed since the layout was last written are
    /// saved again, so a "Close all windows" keeps them.
    pub(crate) fn keep_closed_popouts(&mut self, cx: &mut Context<Self>) {
        if self.sidebar.keep_closed_popouts() {
            self.schedule_ui_save(cx);
        }
    }

    /// After any change to the tab model: terminals follow the layout, the
    /// requested pane takes the keyboard (unless the spawn dialog, the
    /// delete-worktree confirm, the discard or stash drop confirm, the run
    /// confirm, the source-control file menu or a modal notice holds it;
    /// closing it focuses the tab's pane), the spawn dialog's Open in
    /// follows the tabs and the active tab is saved. The session the last
    /// terminal tab focused is remembered before a diff tab takes over. A
    /// diff, viewer, follow or Dashboard tab an open waited for is activated, a diff,
    /// viewer or gate log tab that becomes active takes the keyboard, and the
    /// Dashboard and the Plan board are watched while a tab that draws them is active.
    fn after_tabs_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_focused_session();
        self.record_active_focus();
        self.activate_pending_diff_tab();
        self.reconcile_viewer_tabs(cx);
        self.activate_pending_viewer_tab();
        self.activate_pending_follow_tab();
        self.activate_pending_dashboard_tab();
        self.activate_pending_costs_tab();
        self.activate_pending_plan_tab();
        self.reconcile_panes(window, cx);
        self.reconcile_diff_tabs(cx);
        self.prune_tab_font_sizes();
        self.prune_kept_runs();
        self.prune_kept_subagents();
        self.follow_transcripts();
        self.apply_pane_fonts(false, cx);
        self.refresh_spawn_tabs();
        let keyboard_free = !self.overlay_open();
        if let Some(pane_id) = self.tabs.take_focus_request()
            && keyboard_free
        {
            self.focus_pane_where_drawn(&pane_id, window, cx);
        }
        let active = self.tabs.active_id().map(str::to_owned);
        if active != self.last_active_tab {
            self.last_active_tab = active;
            if keyboard_free
                && !self.focus_active_diff_tab(window, cx)
                && !self.focus_active_viewer_tab(window, cx)
            {
                self.pass_gate_log_focus(window, cx);
            }
            self.reload_active_viewer(cx);
        }
        self.free_hidden_plan_start(window, cx);
        self.sync_dashboard_watch();
        self.sync_plan_watch(cx);
        self.drop_stale_plan_menu(window, cx);
        self.sync_dashboard_repaint(cx);
        self.arm_costs(cx);
        // A gate log tab shown or opened repaints its running run and asks
        // for its ended run's result.
        self.arm_gates_repaint(cx);
        self.arm_gates_history(cx);
        if self.sidebar.set_active_tab(self.tabs.active_id()) {
            self.save_ui();
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|rename| self.tabs.tab(rename.tab_id()).is_none())
        {
            self.renaming = None;
        }
        self.drop_stale_tab_menu();
        let dropped_tab_close = self.refresh_tab_close();
        let dropped_pane_ui = self.drop_stale_pane_ui();
        let dropped_picker = self.drop_stale_sc_picker();
        self.try_wanted_session(window, cx);
        self.try_restore_popouts(window, cx);
        let dropped_changes = self.seed_source_control(window, cx);
        if dropped_tab_close || dropped_pane_ui || dropped_picker || dropped_changes {
            self.after_notice_closed(window, cx);
        }
        cx.notify();
    }

    fn start_drag(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drag = Some(Drag::Sidebar);
        cx.stop_propagation();
    }

    /// Follows a drag: the sidebar or issue detail width, or a split's ratio (kept locally
    /// until the release sends it).
    fn on_drag_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let event_window = window.window_handle().window_id();
        // A move outside every pane counts too: a pane that then slides
        // under the resting pointer was not moved onto.
        self.last_pointer.note(event_window, event.position);
        if !self.drag_started_in(event_window) {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.finish_drag();
            cx.notify();
            return;
        }
        let at = (event.position.x / px(1.0), event.position.y / px(1.0));
        match &mut self.drag {
            Some(Drag::Sidebar) => {
                // The sidebar starts right of the rail, so its width is the
                // pointer's distance from the rail.
                let window_width = window.viewport_size().width / px(1.0);
                self.sidebar.set_width(at.0 - RAIL_WIDTH, window_width);
                self.mark_active_panes_resized(cx);
            }
            Some(Drag::Divider {
                window: drag_window,
                tab_id,
                split_path,
                origin,
                ratio,
            }) => {
                let travelled = (at.0 - origin.0).hypot(at.1 - origin.1);
                let grid = self.layouts.grid(*drag_window);
                if (ratio.is_some() || travelled >= DIVIDER_DRAG_THRESHOLD)
                    && let Some(next) = divider_ratio(&self.tabs, grid, tab_id, split_path, at)
                {
                    self.tabs.set_ratio(tab_id, split_path, next);
                    *ratio = Some(next);
                    let tab_id = tab_id.clone();
                    self.mark_tab_panes_resized(&tab_id, cx);
                }
            }
            Some(Drag::ScSplit) => self.drag_sc_split(at.1),
            Some(Drag::HistoryList(key_id)) => {
                let key_id = key_id.clone();
                self.drag_history_list(&key_id, at.1);
            }
            Some(Drag::PlanDetail) => self.drag_plan_detail(at.0),
            None => {}
        }
        cx.notify();
    }

    /// Whether a drag is under way that started in `window`; a drag never
    /// follows the pointer in another window.
    fn drag_started_in(&self, window: WindowId) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|drag| drag.window(self.layouts.main()) == window)
    }

    fn on_drag_end(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag_started_in(window.window_handle().window_id()) {
            self.finish_drag();
            cx.notify();
        }
        let pane_drop = self.pane_drop.take().is_some();
        let tab_drop = self.tab_drop.take().is_some();
        let sidebar_drop = self.sidebar_drop.take().is_some();
        if pane_drop || tab_drop || sidebar_drop {
            cx.notify();
        }
    }

    /// Lets Esc end a pane or pill drag before gpui dispatches the key to
    /// any keymap action, so a focused text input that binds Esc never sees
    /// it. gpui runs keystroke interceptors before keymap actions and skips
    /// the actions once one stops propagation; it still hands that key to
    /// the first capture listener on the focus path, the root's
    /// [`Self::on_key_capture`], which drops it.
    fn intercept_drag_escape(window: &mut Window, cx: &mut Context<Self>) -> gpui::Subscription {
        let root = cx.weak_entity();
        let handle = window.window_handle();
        cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != handle {
                return;
            }
            match root.update(cx, |this, cx| {
                this.on_drag_escape(&event.keystroke, window, cx)
            }) {
                Ok(true) => cx.stop_propagation(),
                Ok(false) => {}
                Err(err) => tracing::warn!(%err, "drag Esc: the window's root view is gone"),
            }
        })
    }

    /// Esc while a pane or pill drag is under way ends it, whatever has the
    /// keyboard; remembers whether it did, for the root's key capture, so
    /// every key press sets it afresh. Returns whether it did.
    fn on_drag_escape(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.escape_ended_drag = ks.key == "escape" && self.end_drag(window, cx);
        self.escape_ended_drag
    }

    /// Whether the key press under way is an Esc that ended a drag; it is
    /// answered once.
    fn take_drag_escape(&mut self) -> bool {
        std::mem::take(&mut self.escape_ended_drag)
    }

    /// The pane being dragged, while gpui's drag under way is a pane drag.
    pub(crate) fn active_pane_drag(&self, cx: &App) -> Option<&DragPayload> {
        self.pane_drag.as_ref().filter(|_| cx.has_active_drag())
    }

    /// The sidebar container or leaf being dragged, while gpui's drag under
    /// way is a sidebar row drag.
    pub(crate) fn active_sidebar_drag(&self, cx: &App) -> Option<&DragPayload> {
        self.sidebar_drag.as_ref().filter(|_| cx.has_active_drag())
    }

    /// Ends a pane, pill or sidebar row drag without a drop: Esc, or for a
    /// pane drag the loss of its pane or of that pane's session. Any other
    /// gpui drag is left alone. Returns whether such a drag was under way.
    fn end_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.active_pane_drag(cx).is_none()
            && self.active_tab_drag(cx).is_none()
            && self.active_sidebar_drag(cx).is_none()
        {
            return false;
        }
        cx.stop_active_drag(window);
        self.clear_drag_state();
        cx.notify();
        true
    }

    /// Forgets every pane, pill and sidebar row drag and the marks they
    /// draw.
    fn clear_drag_state(&mut self) {
        self.pane_drag = None;
        self.pane_drag_session = None;
        self.pane_drop = None;
        self.tab_drag = None;
        self.tab_drop = None;
        self.sidebar_drag = None;
        self.sidebar_drop = None;
    }

    /// Ends a pane drag whose dragged pane left its tab, took another
    /// session, or whose session left the client: the drop targets and the
    /// overlay worked out from them are stale from then on.
    fn end_dead_pane_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let alive = match self.active_pane_drag(cx) {
            Some(DragPayload::Pane { tab_id, pane_id }) => drag::pane_drag_alive(
                self.tabs.tabs(),
                tab_id,
                pane_id,
                self.pane_drag_session.as_deref(),
                |id| self.sidebar.session(id).is_some(),
            ),
            _ => true,
        };
        if !alive {
            self.end_drag(window, cx);
        }
    }

    /// Ends a drag: a dragged width is saved; a moved divider's ratio goes
    /// to the daemon.
    fn finish_drag(&mut self) {
        match self.drag.take() {
            Some(Drag::Sidebar | Drag::ScSplit | Drag::HistoryList(_) | Drag::PlanDetail) => {
                self.save_ui();
            }
            Some(Drag::Divider {
                tab_id,
                split_path,
                ratio: Some(ratio),
                ..
            }) => self.send_to(
                &HostKey::Local,
                ClientMessage::SetPaneRatio {
                    tab_id,
                    split_path,
                    ratio,
                },
            ),
            Some(Drag::Divider { ratio: None, .. }) | None => {}
        }
    }

    /// Folds a tab message in, ending a divider drag whose tree it rebuilt.
    /// Returns whether the message was a tab message.
    fn fold_tabs(
        &mut self,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let drag_tree = self.divider_tree_before(msg);
        let popped_focus = self.popped_tab_focus();
        if !self.tabs.apply(msg) {
            return false;
        }
        self.drop_stale_divider_drag(drag_tree);
        self.confirm.disarm();
        self.disarm_run_stop();
        self.follow_popout_moves(cx);
        self.after_tabs_change(window, cx);
        self.focus_moved_popped_panes(popped_focus, window, cx);
        self.refresh_popout_titles(cx);
        self.prune_popouts(cx);
        true
    }

    /// Folds a tab-list message, then drops a container menu whose tab,
    /// repo or workspace it removed and clears the drop targets it may have
    /// rebuilt; every message also ends a pane drag whose dragged pane or
    /// session is gone. Answers whether the message folded a tab list.
    fn fold_tabs_and_drop_stale_menus(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let folded = *host == HostKey::Local && self.fold_tabs(msg, window, cx);
        self.drop_stale_container_menu(window, cx);
        if folded {
            self.pane_drop = None;
            self.drop_stale_pill_drag(window, cx);
            if matches!(msg, DaemonMessage::Tabs { .. }) {
                self.after_this_pc_tabs();
            }
            self.rehost_stranded_panes();
            self.prune_remote_panes();
        }
        self.end_dead_pane_drag(window, cx);
        folded
    }

    /// The tree an in-flight divider drag points into, kept when `msg` can
    /// rebuild it and compared after the fold.
    fn divider_tree_before(&self, msg: &DaemonMessage) -> Option<(String, GridNode)> {
        if matches!(
            msg,
            DaemonMessage::Tabs { .. }
                | DaemonMessage::TabUpdated { .. }
                | DaemonMessage::TabRemoved { .. }
        ) {
            self.divider_drag_tree()
        } else {
            None
        }
    }

    /// The tree an in-flight divider drag's `split_path` points into, if any.
    fn divider_drag_tree(&self) -> Option<(String, GridNode)> {
        let Some(Drag::Divider { tab_id, .. }) = &self.drag else {
            return None;
        };
        let grid = self.tabs.tab(tab_id)?.grid()?.clone();
        Some((tab_id.clone(), grid))
    }

    /// A tab update that rebuilt the dragged tab's tree renumbers its splits,
    /// so the drag's held path would land the ratio on a split the press did
    /// not grab. The drag ends instead, and its release sends nothing.
    fn drop_stale_divider_drag(&mut self, before: Option<(String, GridNode)>) {
        let Some((tab_id, before)) = before else {
            return;
        };
        let still_dragging = matches!(
            &self.drag,
            Some(Drag::Divider { tab_id: dragged, .. }) if *dragged == tab_id
        );
        if !still_dragging {
            return;
        }
        let after = self.tabs.tab(&tab_id).and_then(|tab| tab.grid().cloned());
        if after.as_ref() != Some(&before) {
            self.drag = None;
        }
    }

    /// Opens the daemon flyout, closing the accounts popover, or closes it
    /// when open.
    fn toggle_flyout(&mut self) {
        if self.flyout_open {
            self.close_flyout();
        } else {
            self.accounts_open = false;
            self.flyout_open = true;
        }
    }

    /// Closes the daemon flyout and the accounts popover: every site that
    /// closes the footer's popovers calls this one.
    fn close_flyout(&mut self) {
        self.flyout_open = false;
        self.accounts_open = false;
        self.stop.reset();
    }

    /// Restart the daemon. The old daemon's handshake is dropped so the
    /// flyout never shows its port, pid or protocol; the next ensure brings
    /// the new one.
    fn restart(&mut self) {
        self.pair_on_not_approved(HostKey::Local);
        self.command_to(&HostKey::Local, NetCommand::Restart);
        self.clear_handshake(&HostKey::Local);
        self.close_flyout();
    }

    fn click_stop(&mut self) {
        if !self.capabilities().manages_daemon() {
            tracing::warn!("ignoring Stop: the connected daemon is a remote host's");
            return;
        }
        if self.stop.click() {
            self.command_to(&HostKey::Local, NetCommand::Stop);
            self.close_flyout();
        }
    }

    /// `host`'s network thread sent `event` on its connection `generation`;
    /// one sent on a connection since replaced or let go is dropped.
    fn on_net(
        &mut self,
        host: &HostKey,
        generation: u64,
        event: NetEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_current_connection(host, generation) {
            tracing::debug!(
                ?host,
                generation,
                "dropping an event from a replaced connection"
            );
            return;
        }
        // Only the connection and the session list move the exit dialog's
        // wait, walk and focus.
        let exit_relevant = match &event {
            NetEvent::State(_) => true,
            NetEvent::Message(msg) => matches!(
                **msg,
                DaemonMessage::Sessions { .. }
                    | DaemonMessage::SessionUpdated { .. }
                    | DaemonMessage::SessionRemoved { .. }
            ),
            NetEvent::Handshake(_)
            | NetEvent::DaemonId(_)
            | NetEvent::ShutdownSent
            | NetEvent::ShutdownFailed
            | NetEvent::StopFailed(_)
            | NetEvent::HostKeyUnverified { .. }
            | NetEvent::Paired
            | NetEvent::PairingLost
            | NetEvent::TokenSaveFailed
            | NetEvent::PairRequestSent => false,
        };
        let pairing_input = device_pairing_view::PairingInput::of(&event);
        let moves_badge = taskbar_badge::moves_badge(&event);
        match event {
            NetEvent::State(conn) => {
                let auth_failed =
                    matches!(conn.state(), crate::connection::State::AuthFailed { .. });
                self.on_conn_state(host, conn, window, cx);
                if !auth_failed {
                    self.set_unverified_fingerprint(host, None);
                }
            }
            NetEvent::Handshake(info) => self.set_handshake(host, info),
            NetEvent::DaemonId(id) => {
                self.drop_if_duplicate(host, Some(&id), window, cx);
            }
            NetEvent::Message(msg) => {
                let reseed = moves_source_control_inputs(&msg);
                self.on_message(host, generation, *msg, window, cx);
                let dropped_picker = self.drop_stale_sc_picker();
                let dropped_changes = reseed && self.seed_source_control(window, cx);
                if dropped_picker || dropped_changes {
                    self.after_notice_closed(window, cx);
                }
            }
            NetEvent::ShutdownSent => self.on_shutdown_sent(),
            NetEvent::ShutdownFailed => self.on_shutdown_failed(window, cx),
            NetEvent::StopFailed(reason) => self.push_toast(
                ToastKind::Error,
                "Could not stop the daemon",
                Some(reason),
                cx,
            ),
            NetEvent::HostKeyUnverified { fingerprint } => {
                self.set_unverified_fingerprint(host, Some(fingerprint));
                cx.notify();
            }
            NetEvent::Paired
            | NetEvent::PairingLost
            | NetEvent::TokenSaveFailed
            | NetEvent::PairRequestSent => {}
        }
        // A Welcome that forgot the rows, a host that stopped listing the
        // feature or a dropped connection takes the accounts chip away; its
        // popover closes with it rather than reopening when the chip comes
        // back. A row that no longer offers a draft's Clear drops its arm.
        self.drop_what_an_event_took();
        self.refresh_tab_close_after_event(window, cx);
        if moves_badge {
            self.schedule_taskbar_badge(window, cx);
        }
        // The overlay covers the footer; a flyout left open under it would
        // reappear (possibly armed) when the overlay goes. Only This PC's own
        // events close these: a connected remote host's events leave its
        // menus and dialogs alone while the overlay shows as a banner.
        if *host == HostKey::Local && self.conn().overlay().is_some() {
            self.close_flyout();
            self.close_spawn_dialog(window, cx);
            self.close_shell_dialog(window, cx);
            self.close_fetch_dialog(window, cx);
            self.close_workspace_creator(window, cx);
            self.close_preset_wizard_of(&HostKey::Local, window, cx);
            self.vscode_suggestions.clear();
            self.cwd_workspace_scans
                .retain(|(host, _), _| *host != HostKey::Local);
            self.close_appearance_editor(window, cx);
            self.close_discard_confirm(window, cx);
            self.close_stash_drop_confirm(window, cx);
            self.reset_session_ui(window, cx);
            self.reset_notices(window, cx);
            self.reset_undo(cx);
            self.close_recover_on_overlay(window, cx);
            self.reset_pairing(window, cx);
            self.reset_devices(window, cx);
        }
        if let Some(input) = pairing_input {
            self.on_device_pairing_input(host, input, window, cx);
        }
        if exit_relevant {
            self.after_exit_event(window, cx);
        }
        cx.notify();
    }

    /// `host`'s network thread reported its connection's new state, `conn`.
    fn on_conn_state(
        &mut self,
        host: &HostKey,
        conn: Connection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A remote host's old address's slice goes before its new state
        // does; This PC's target never moves.
        let moved = *host != HostKey::Local
            && self
                .conn_of(host)
                .is_some_and(|old| old.target() != conn.target());
        if moved {
            tracing::info!(?host, "the host's address changed");
            self.keep_followed_snapshots(host);
            self.clear_remote_slice(host, window, cx);
        }
        // A remote host's disconnect clears nothing: its slice stays as it
        // last stood. What went with the connection goes.
        if !conn.is_open() {
            self.on_host_closed(host, window, cx);
            self.remote_update_dropped(host, window, cx);
            self.drop_host_compactions(host, cx);
        }
        if !conn.is_open() && *host == HostKey::Local {
            self.agent_tabs.forget_applies(&HostKey::Local);
            self.launch_last.clear();
            self.forget_host_update(cx);
            self.reset_plan_for_target(host);
            self.drop_stale_plan_menu(window, cx);
        }
        // The handshake, the fetches streaming over the connection and the
        // remote access status are the old target's daemon's.
        if moved {
            self.clear_handshake(host);
        }
        // A Stop that went through clears This PC's handshake with the daemon
        // it stopped; one still being awaited, or one that failed on a live
        // socket, keeps the port, pid and token path the flyout shows.
        if *host == HostKey::Local && matches!(conn.footer(0).dot, DotKind::Stopped) {
            self.clear_handshake(host);
        }
        if moved && conn.is_open() {
            self.end_fetches_on_disconnect(host, window, cx);
            self.set_remote_status(host, None, cx);
        }
        let state = conn.state().clone();
        self.set_conn(host, conn);
        self.refresh_follows_logs(host, cx);
        // A sidebar leaf's drag outlives its host's connection, but the
        // marks it puts up follow it: an overlay over a pane goes once the
        // leaf's host stops being online, and a run's or a subagent's leaf
        // with it.
        if self.is_remote_offline(host)
            && matches!(
                self.active_sidebar_drag(cx),
                Some(
                    DragPayload::Leaf {
                        host: leaf_host, ..
                    } | DragPayload::Run {
                        host: leaf_host, ..
                    } | DragPayload::Subagent {
                        host: leaf_host, ..
                    } | DragPayload::RunSubagent {
                        host: leaf_host, ..
                    }
                ) if leaf_host == host
            )
        {
            self.pane_drop = None;
            cx.notify();
        }
        self.release_duplicates_if_ended(host, &state, window, cx);
        if *host == HostKey::Local {
            self.follow_settings_target();
        }
        self.on_spawn_host_connection(host, window, cx);
    }

    /// Folds a message in to the file fetches, the diff, viewer, follow and
    /// Dashboard tabs and the source-control panel's parts; returns whether
    /// nothing else is owed it.
    fn on_panel_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.on_fetch_message(host, msg, window, cx)
            || self.on_diff_message(host, msg, window, cx)
            || self.on_viewer_message(host, msg, window, cx)
            || self.on_follow_message(host, msg, window, cx)
            || self.on_dashboard_message(host, msg, window, cx)
            || self.on_board_tab_message(host, msg, window, cx)
            || self.on_sc_panel_message(host, msg, window, cx)
            || self.on_upload_message(host, msg, cx)
    }

    /// Folds a Costs or Plan tab open's answer in; returns whether nothing
    /// else is owed it.
    fn on_board_tab_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.on_costs_tab_message(host, msg, window, cx)
            || self.on_plan_tab_message(host, msg, window, cx)
    }

    /// Folds the message into the sidebar, and forgets the remembered
    /// session when the message removes it. A message that changed the Needs
    /// You list re-arms the panel's repaint, so its cycle follows the
    /// youngest wait rather than the list as it stood when the timer was
    /// armed.
    fn fold_sidebar(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        main_active: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.dispatch_runs_allowed(host, msg) {
            return;
        }
        let before = moves_needs_you(msg).then(|| self.needs_you_list());
        // The main window's focused session is watched only while that
        // window is active: a turn ending there while the owner is in
        // another app, or the window is minimized, ends unseen.
        let focused = self.shown_session().filter(|_| main_active);
        self.sidebar.set_focused_session(focused.as_deref());
        self.keep_followed_runs(host, msg);
        self.keep_followed_subagents(host, msg);
        if matches!(
            msg,
            DaemonMessage::DispatchRuns { .. }
                | DaemonMessage::DispatchRunUpdated { .. }
                | DaemonMessage::DispatchRunRemoved { .. }
        ) {
            self.follow_transcripts();
        }
        self.sidebar.apply(host, msg);
        // A session focused in a pop-out is shown too: a turn ending there
        // is seen. `popout_focused` holds a terminal only while its pop-out
        // window is active (`PopoutView::report_shown`).
        if let Some(session) = self.popout_focused_session() {
            self.mark_session_seen(Some(&session.host), &session.id, cx);
        }
        self.prune_container_row_focus();
        self.prune_preselected_target();
        self.forget_remembered_session(msg);
        if before.is_some_and(|before| self.needs_you_list() != before) {
            self.arm_needs_you_repaint(cx);
        }
        if matches!(
            msg,
            DaemonMessage::Sessions { .. }
                | DaemonMessage::SessionUpdated { .. }
                | DaemonMessage::SessionRemoved { .. }
        ) {
            self.refresh_popout_titles(cx);
            self.refresh_host_rebind(host, cx);
            self.refresh_follows_logs(host, cx);
            self.follow_waits(cx);
        }
    }

    /// Whether `msg` may fold into `host`'s slice: a dispatch run list,
    /// update or removal only from a connection that supports dispatch runs;
    /// every other message always.
    fn dispatch_runs_allowed(&self, host: &HostKey, msg: &DaemonMessage) -> bool {
        !matches!(
            msg,
            DaemonMessage::DispatchRuns { .. }
                | DaemonMessage::DispatchRunUpdated { .. }
                | DaemonMessage::DispatchRunRemoved { .. }
        ) || self
            .conn_of(host)
            .is_some_and(|conn| conn.supports(protocol::FEATURE_DISPATCH_RUNS))
    }

    /// Remembers the session the active terminal tab focuses, so the
    /// source-control panel keeps reading it while a diff tab is active.
    fn remember_focused_session(&mut self) {
        if let Some(id) = self.focused_session() {
            self.last_focused_session = Some(id);
        }
    }

    /// Drops the remembered session once the daemon removes it, or its
    /// whole list no longer names it.
    fn forget_remembered_session(&mut self, msg: &DaemonMessage) {
        let Some(remembered) = self.last_focused_session.as_deref() else {
            return;
        };
        let gone = match msg {
            DaemonMessage::SessionRemoved { session_id } => session_id.as_str() == remembered,
            DaemonMessage::Sessions { sessions } => !sessions
                .iter()
                .any(|session| session.id.as_str() == remembered),
            _ => false,
        };
        if gone {
            self.last_focused_session = None;
        }
    }

    /// Folds `host`'s gate state from `msg`: a `GateState` push sets it, a
    /// `Welcome` clears it until the next push, and a `GateHistory` answering
    /// the request pending on that host is kept for its rows. A
    /// `GateSlotCountSet` ends the stepper write it answers, which only This
    /// PC has. The phone shows no gates, so it keeps none.
    fn on_gates_message(&mut self, host: &HostKey, msg: &DaemonMessage, cx: &mut Context<Self>) {
        if self.shape == RootShape::Phone {
            return;
        }
        match msg {
            DaemonMessage::GateState { state } => self.on_gate_state(host, state.as_deref(), cx),
            DaemonMessage::GateHistory {
                request_id: Some(id),
                runs,
                open,
                summary,
            } => {
                let history = gates_view::History {
                    runs: runs.clone(),
                    open: open.clone(),
                    summary: summary.clone(),
                };
                self.on_gate_history(host, id, history, cx);
            }
            DaemonMessage::GateSlotCountSet {
                request_id: Some(id),
                ..
            } if *host == HostKey::Local => self.on_gate_step_answered(id, cx),
            DaemonMessage::Welcome { .. } => self.on_gates_welcome(host, cx),
            _ => {}
        }
    }

    /// The panel the rail shows and lights: the stored activity, except a
    /// stored Gates while no host has a gate state, which shows Sessions.
    /// The stored value is kept, for the state's return.
    #[must_use]
    pub fn shown_activity(&self) -> Activity {
        match self.sidebar.activity() {
            Activity::Gates if !self.gates_ui.any_state() => Activity::Sessions,
            activity => activity,
        }
    }

    /// The phone's Notifications switch per saved tailnet host.
    pub(crate) fn push_hosts(&self) -> &phone::push::PushHosts {
        &self.push
    }

    /// The phone's Notifications switches, to step.
    pub(crate) fn push_hosts_mut(&mut self) -> &mut phone::push::PushHosts {
        &mut self.push
    }

    /// Which of the window's connections `host`'s is, while it holds one.
    pub(crate) fn connection_generation(&self, host: &HostKey) -> Option<u64> {
        self.hosts.get(host).map(hosts::HostConn::generation)
    }

    /// Folds `host`'s `PushStatus` when it answers the request its
    /// Notifications switch has out; its `Error` folds in
    /// [`Self::on_push_refused`].
    fn on_push_message(&mut self, host: &HostKey, msg: &DaemonMessage, cx: &mut Context<Self>) {
        if self.push.on_message(host, msg) {
            cx.notify();
        }
    }

    /// `host`'s Linear context: kept for the panes that attach one of its
    /// sessions later, and handed to each of its panes now. Its issues fill
    /// the hover card's cache; a `Welcome` ends its requests in flight.
    fn on_linear_message(&mut self, host: &HostKey, msg: &DaemonMessage, cx: &mut Context<Self>) {
        match msg {
            DaemonMessage::Welcome { .. } => self.linear_issues.reconnected(host),
            DaemonMessage::LinearContext {
                team_keys,
                workspace,
                key_configured,
            } => {
                let context =
                    links::IssueContext::new(team_keys, workspace.as_deref(), *key_configured)
                        .with_enabled(self.linear_enabled(host));
                self.linear_contexts.insert(host.clone(), context.clone());
                self.linear_issues.set_key_configured(host, *key_configured);
                for view in self.pane_views_on(host) {
                    view.update(cx, |pane, cx| pane.set_issue_context(context.clone(), cx));
                }
                self.set_chat_issue_context(host, &context);
                self.refresh_linear_card(host, cx);
            }
            DaemonMessage::LinearIssues { issues } => {
                self.linear_issues.upsert(host, issues);
                self.refresh_linear_card(host, cx);
            }
            _ => {}
        }
    }

    /// Folds what `msg` from `host` says about its Linear settings; when it
    /// turns the host's Linear on or off, its panes read their links
    /// again, and off closes its open card.
    fn on_linear_settings_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) {
        let was = self.linear_enabled(host);
        if !self.linear_settings.fold(host, msg) {
            return;
        }
        if self.linear_enabled(host) != was {
            self.follow_linear_switch(host, cx);
        }
        cx.notify();
    }

    /// Whether `host` has Linear on: its daemon's last `LinearStatus` says,
    /// and a daemon that sent none (one without `linear_settings`) is on.
    pub(crate) fn linear_enabled(&self, host: &HostKey) -> bool {
        self.linear_settings.enabled(host).unwrap_or(true)
    }

    /// `host`'s Linear went on or off: its context and its panes' follow,
    /// and off closes the card a pane of `host` shows.
    fn follow_linear_switch(&mut self, host: &HostKey, cx: &mut Context<Self>) {
        let enabled = self.linear_enabled(host);
        tracing::info!(
            ?host,
            enabled,
            "linear: the host's issue links follow its switch"
        );
        if let Some(context) = self.linear_contexts.remove(host) {
            self.linear_contexts
                .insert(host.clone(), context.with_enabled(enabled));
        }
        let context = self.issue_context_of(host);
        for view in self.pane_views_on(host) {
            view.update(cx, |pane, cx| pane.set_issue_context(context.clone(), cx));
        }
        self.set_chat_issue_context(host, &context);
        if enabled {
            return;
        }
        let Some(anchor) = self.linear_card.take_if(|anchor| anchor.host == *host) else {
            return;
        };
        if let Some(slot) = self.panes.get(&anchor.pane_id) {
            let view = slot.view().clone();
            view.update(cx, term_view::TerminalPane::drop_linear_card);
        }
    }

    /// A Linear card event of terminal `slot_id`, a pane of `host`: asks
    /// for a hovered issue, or shows or hides the pane's card.
    pub(crate) fn on_card_event(
        &mut self,
        slot_id: &str,
        host: Option<HostKey>,
        event: &PaneEvent,
        cx: &mut Context<Self>,
    ) {
        match (event, host) {
            (PaneEvent::AskLinearIssue { identifier }, Some(host)) => {
                self.ask_linear_issue(&host, identifier);
            }
            (
                PaneEvent::ShowLinearCard {
                    identifier,
                    web_url,
                },
                Some(host),
            ) if self.linear_enabled(&host) => {
                let anchor = linear_card::CardAnchor {
                    host,
                    pane_id: slot_id.to_owned(),
                    identifier: identifier.clone(),
                    web_url: web_url.clone(),
                };
                self.show_linear_card(anchor, cx);
            }
            (PaneEvent::HideLinearCard, _)
                if self
                    .linear_card
                    .as_ref()
                    .is_some_and(|anchor| anchor.pane_id == slot_id) =>
            {
                self.linear_card = None;
            }
            _ => {}
        }
    }

    /// A pane of `host` hovered issue `identifier`: asks `host`'s daemon
    /// for it when it lists `linear_links` and no request for it is in
    /// flight. The daemon decides whether its copy is fresh.
    fn ask_linear_issue(&mut self, host: &HostKey, identifier: &str) {
        let supported = self
            .conn_of(host)
            .is_some_and(|conn| conn.supports(protocol::FEATURE_LINEAR_LINKS));
        if supported && self.linear_issues.ask(host, identifier) {
            self.send_to(
                host,
                ClientMessage::GetLinearIssues {
                    identifiers: vec![identifier.to_owned()],
                    request_id: None,
                },
            );
        }
    }

    /// A pane shows the card `anchor` names: any other pane's card goes, so
    /// one shows at a time, and the pane is told what the card shows.
    fn show_linear_card(&mut self, anchor: linear_card::CardAnchor, cx: &mut Context<Self>) {
        let other = self
            .linear_card
            .take()
            .filter(|old| old.pane_id != anchor.pane_id)
            .and_then(|old| self.panes.get(&old.pane_id))
            .map(|slot| slot.view().clone());
        if let Some(view) = other {
            view.update(cx, term_view::TerminalPane::drop_linear_card);
        }
        let host = anchor.host.clone();
        self.linear_card = Some(anchor);
        self.phone_card_drag.cancelled();
        self.refresh_linear_card(&host, cx);
        cx.notify();
    }

    /// Tells the pane showing a card of `host` what it shows now.
    fn refresh_linear_card(&mut self, host: &HostKey, cx: &mut Context<Self>) {
        let Some(anchor) = self
            .linear_card
            .as_ref()
            .filter(|anchor| anchor.host == *host)
        else {
            return;
        };
        let card = self.linear_issues.card(
            host,
            &anchor.identifier,
            &anchor.web_url,
            chrono::Utc::now(),
        );
        if let Some(slot) = self.panes.get(&anchor.pane_id) {
            let view = slot.view().clone();
            view.update(cx, |pane, cx| pane.set_linear_card(card, cx));
        }
    }

    /// Puts away the card shown, the phone's or a pane's: its pane drops
    /// it.
    pub fn dismiss_linear_card(&mut self, cx: &mut Context<Self>) {
        self.phone_card_drag.cancelled();
        let Some(anchor) = self.linear_card.take() else {
            return;
        };
        if let Some(slot) = self.panes.get(&anchor.pane_id) {
            let view = slot.view().clone();
            view.update(cx, term_view::TerminalPane::drop_linear_card);
        }
        cx.notify();
    }

    /// A tap on issue `identifier`, whose web address is `web_url`, in a
    /// phone chat or a session title: asks `host` for the issue once and
    /// raises its card as the phone's sheet, or, on a host that cannot
    /// answer, opens the link.
    pub(crate) fn phone_raise_card(
        &mut self,
        host: &HostKey,
        identifier: &str,
        web_url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.phone_raises_card(host) {
            self.open_issue_link(web_url, host, window, cx);
            return;
        }
        self.ask_linear_issue(host, identifier);
        let anchor = linear_card::CardAnchor {
            host: host.clone(),
            pane_id: linear_card::PHONE_CARD_PANE.to_owned(),
            identifier: identifier.to_owned(),
            web_url: web_url.to_owned(),
        };
        self.show_linear_card(anchor, cx);
        cx.notify();
    }

    /// Takes down the card a phone chat or a title raised, while one is up;
    /// a terminal's own card stays its pane's to take down.
    pub(crate) fn dismiss_phone_card(&mut self, cx: &mut Context<Self>) {
        let raised = self
            .linear_card
            .as_ref()
            .is_some_and(|anchor| anchor.pane_id == linear_card::PHONE_CARD_PANE);
        if raised {
            self.dismiss_linear_card(cx);
        }
    }

    /// A tap on the gutter dot at `index` of the phone's terminal
    /// `pane_id`: its command's sheet rises, its texts taken now. Nothing
    /// when the dot stands for no command.
    pub(crate) fn open_phone_shell_sheet(
        &mut self,
        pane_id: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(command) = self.pane_shell_command(pane_id, index, cx) else {
            return;
        };
        self.phone_shell_sheet = Some(ShellSheet {
            pane_id: pane_id.to_owned(),
            session_id: self.pane_session(pane_id),
            header: command.header,
            command: command.command,
            output: command.output,
        });
        cx.notify();
    }

    /// Takes the phone's shell sheet down, while it is up.
    pub(crate) fn dismiss_phone_shell_sheet(&mut self, cx: &mut Context<Self>) {
        if self.phone_shell_sheet.take().is_some() {
            cx.notify();
        }
    }

    /// The shell sheet the phone's Terminal page draws, while one is up for
    /// the phone's open terminal; `None` otherwise.
    pub(crate) fn phone_shell_sheet(&self) -> Option<&ShellSheet> {
        self.phone_shell_sheet
            .as_ref()
            .filter(|sheet| self.is_phone_terminal(&sheet.pane_id))
    }

    /// The header line the phone's shell sheet shows, while it is up.
    #[must_use]
    pub fn phone_shell_sheet_header(&self) -> Option<String> {
        self.phone_shell_sheet().map(|sheet| sheet.header.clone())
    }

    /// Whether the phone's shell sheet's "Re-run command" acts
    /// ([`Self::can_rerun_command`]); `false` while no sheet is up.
    #[must_use]
    pub fn phone_shell_can_rerun(&self, cx: &App) -> bool {
        self.phone_shell_sheet().is_some_and(|sheet| {
            self.can_rerun_command(
                &sheet.pane_id,
                sheet.session_id.as_deref(),
                &sheet.command,
                cx,
            )
        })
    }

    /// A copy row of the phone's shell sheet: `text` goes on the
    /// clipboard, chip included, and the sheet goes down.
    pub(crate) fn phone_shell_copy(&mut self, text: &str, cx: &mut Context<Self>) {
        self.copy_to_clipboard(text, cx);
        self.dismiss_phone_shell_sheet(cx);
    }

    /// The phone's shell sheet's "Re-run command": the sheet goes down and
    /// its command is typed at its pane with no Enter. Nothing while it
    /// cannot be typed again ([`Self::phone_shell_can_rerun`]).
    pub(crate) fn phone_shell_rerun(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.phone_shell_can_rerun(cx) {
            return;
        }
        let Some(sheet) = self.phone_shell_sheet.take() else {
            return;
        };
        cx.notify();
        if let Some(view) = self
            .panes
            .get(&sheet.pane_id)
            .map(|slot| slot.view().clone())
        {
            view.update(cx, |pane, cx| {
                pane.rerun_command(&sheet.command, window, cx);
            });
        }
    }

    /// The card the phone's card sheet draws: that of the issue
    /// `self.linear_card` names, while the pane it anchors on is the
    /// phone's terminal or a phone chat or title raised it; `None`
    /// otherwise.
    pub(crate) fn phone_linear_card(&self) -> Option<linear_card::Card> {
        let anchor = self.linear_card.as_ref().filter(|anchor| {
            anchor.pane_id == linear_card::PHONE_CARD_PANE
                || self.is_phone_terminal(&anchor.pane_id)
        })?;
        Some(self.linear_issues.card(
            &anchor.host,
            &anchor.identifier,
            &anchor.web_url,
            chrono::Utc::now(),
        ))
    }

    /// The touch dragging the phone's card sheet.
    pub(crate) fn phone_card_drag(&mut self) -> &mut linear_card_view::SheetDrag {
        &mut self.phone_card_drag
    }

    /// The phone's card sheet's drag, to read its offset and height.
    pub(crate) fn phone_card_drag_ref(&self) -> &linear_card_view::SheetDrag {
        &self.phone_card_drag
    }

    /// The phone card sheet's Open in Linear: opens the card's issue on its
    /// host, then takes the card down.
    pub(crate) fn open_phone_linear_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.phone_linear_card() else {
            return;
        };
        if let Some(host) = self.linear_card.as_ref().map(|anchor| anchor.host.clone()) {
            self.open_issue_link(&card.open_url, &host, window, cx);
        }
        self.dismiss_linear_card(cx);
    }

    /// The Linear context `host`'s panes read issue links against: its last
    /// one, or none, which links only issue URLs; with Linear off on
    /// `host`, none at all.
    pub(crate) fn issue_context_of(&self, host: &HostKey) -> links::IssueContext {
        self.linear_contexts
            .get(host)
            .cloned()
            .unwrap_or_default()
            .with_enabled(self.linear_enabled(host))
    }

    /// What this render's session title chips read: each host's Linear
    /// context and the issues its daemon sent.
    pub(crate) fn title_chips(&self) -> linear_card::TitleChips<'_> {
        linear_card::TitleChips {
            contexts: &self.linear_contexts,
            issues: &self.linear_issues,
            now: chrono::Utc::now(),
        }
    }

    /// What a hover on title chip `chip` does: the pointer coming onto it
    /// asks the chip's host for its issue, as a terminal hover does.
    pub(crate) fn ask_on_chip_hover(
        chip: &linear_card::TitleChip,
        cx: &mut Context<Self>,
    ) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let (host, identifier) = (chip.host.clone(), chip.identifier.clone());
        cx.listener(move |this, hovered: &bool, _, _| {
            if *hovered {
                this.ask_linear_issue(&host, &identifier);
            }
        })
    }

    /// The card title chip `chip`'s tooltip shows now, from its host's
    /// cache.
    pub(crate) fn chip_card(&self, chip: &linear_card::TitleChip) -> linear_card::Card {
        self.linear_issues.card(
            &chip.host,
            &chip.identifier,
            &chip.web_url,
            chrono::Utc::now(),
        )
    }

    /// A daemon refusal from `host` carrying `request_id`: when it answers
    /// the request `host`'s Notifications switch has out, the switch shows
    /// it. Returns whether it did.
    fn on_push_refused(
        &mut self,
        host: &HostKey,
        request_id: &str,
        message: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let answered = self.push.on_refused(host, request_id, message);
        if answered {
            tracing::info!(?host, "phone: the daemon refused a push request");
            cx.notify();
        }
        answered
    }

    /// Keeps a copy of `msg` from `host` for the phone's spawn form while it
    /// listens: only the replies the form and its spawn tracker read. The
    /// phone takes them when the root view notifies.
    pub(crate) fn on_phone_spawn_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) {
        if self.phone_spawn_listening && phone::spawn::spawn_reads(msg) {
            self.phone_spawn_inbox.push((host.clone(), msg.clone()));
            cx.notify();
        }
    }

    /// The replies kept for the phone's spawn form since it last took them,
    /// oldest first.
    pub(crate) fn take_phone_spawn_messages(&mut self) -> Vec<(HostKey, DaemonMessage)> {
        std::mem::take(&mut self.phone_spawn_inbox)
    }

    /// Starts or stops keeping replies for the phone's spawn form; stopping
    /// drops what it had not taken.
    pub(crate) fn set_phone_spawn_listening(&mut self, on: bool) {
        self.phone_spawn_listening = on;
        if !on {
            self.phone_spawn_inbox.clear();
        }
    }

    fn on_message(
        &mut self,
        host: &HostKey,
        generation: u64,
        mut msg: DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_current_connection(host, generation) {
            tracing::debug!(
                ?host,
                generation,
                "dropping an event from a replaced connection"
            );
            return;
        }
        if let DaemonMessage::Welcome { daemon_id, .. } = &msg
            && self.drop_if_duplicate(host, daemon_id.as_deref(), window, cx)
        {
            return;
        }
        if self.on_safe_start_message(host, &mut msg, window, cx) {
            return;
        }
        self.settings_ok_hears(host, &msg, window, cx);
        // The sidebar takes the message before the panes do, so what a
        // snapshot changed is read from the old one.
        let (moved, exit_discard, finished) = self.before_fold(host, &msg);
        // Windows deactivates a window it minimizes, so a minimized window
        // watches no session.
        self.fold_sidebar(host, &msg, window.is_window_active(), cx);
        self.record_host_session_count(host, &msg);
        if let Some(discard) = exit_discard {
            self.send_to(host, discard);
        }
        // Windows deactivates a window it minimizes, so a minimized window
        // counts as not focused.
        self.notify_on(host, &msg, finished, window.is_window_active(), cx);
        self.on_summarizer_message(host, &msg, cx);
        self.on_linear_settings_message(host, &msg, cx);
        self.on_accounts_message(host, &msg, cx);
        self.on_gates_message(host, &msg, cx);
        self.on_costs_message(host, &msg, cx);
        self.on_plan_message(host, &msg, cx);
        self.on_perf_message(host, &msg, cx);
        self.on_host_update_message(host, &msg, cx);
        self.on_client_update_message(host, &msg, cx);
        self.on_remote_update_message(host, &msg, cx);
        self.on_shell_message(host, &msg, window, cx);
        self.on_subagent_listing(host, &msg);
        self.on_transcript_message(host, &msg, cx);
        self.on_host_rebind_message(host, &msg, cx);
        self.on_push_message(host, &msg, cx);
        self.on_linear_message(host, &msg, cx);
        if self.phone_replies.on_message(host, &msg) {
            cx.notify();
        }
        self.on_phone_spawn_message(host, &msg, cx);
        self.on_phone_layouts_message(host, &msg, cx);
        if matches!(msg, DaemonMessage::Welcome { .. }) && self.phone_stats.host_reset(host) {
            cx.notify();
        }
        if matches!(msg, DaemonMessage::Welcome { .. }) && self.phone_browse.host_reset(host) {
            cx.notify();
        }
        if self.on_panel_message(host, &msg, window, cx) {
            return;
        }
        self.drop_stale_session_ui(window, cx);
        self.on_spawn_dialog_message(host, &msg, window, cx);
        self.on_launch_last_message(host, &msg, cx);
        self.on_dialog_message(host, &msg, window, cx);
        if self.on_vscode_message(host, &msg, window, cx) {
            return;
        }
        // Tabs are This PC's layout: a remote host's tab list draws nothing
        // here.
        if let DaemonMessage::Tabs { tabs } = &msg
            && *host == HostKey::Local
        {
            self.on_tab_list(tabs, window, cx);
        }
        if self.fold_tabs_and_drop_stale_menus(host, &msg, window, cx) {
            return;
        }
        if self.on_notice_message(host, &msg, cx) {
            return;
        }
        self.dispatch_message(host, msg, moved, window, cx);
    }

    /// Hands a daemon message the folds before it did not take to its
    /// handler; `moved` is whether a session update moved the session.
    fn dispatch_message(
        &mut self,
        host: &HostKey,
        msg: DaemonMessage,
        moved: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match msg {
            DaemonMessage::Welcome { .. } => self.on_welcome(host, window, cx),
            DaemonMessage::Error {
                message,
                request_id: id,
                code,
            } => {
                if let Some(request_id) = &id {
                    self.pane_forgets.rebind_refused(request_id);
                    if self.pane_forgets.rehost_refused(request_id) {
                        self.rehost_stranded_panes();
                    }
                }
                let failure = DaemonFailure {
                    message,
                    request_id: id.as_deref(),
                    code: code.as_deref(),
                };
                self.on_daemon_failure(host, failure, window, cx);
            }
            DaemonMessage::ActionFailed {
                title,
                detail,
                hint,
                request_id,
            } => {
                let notice = ActionFailedNotice {
                    title,
                    detail,
                    hint,
                };
                self.on_action_failed(notice, request_id.as_deref(), window, cx);
            }
            DaemonMessage::CheckoutConfirmRequired {
                repo_id,
                branch,
                dirty_count,
                request_id,
            } => self.ask_checkout(repo_id, branch, dirty_count, request_id, window, cx),
            DaemonMessage::LayoutInitRequired {
                has_legacy,
                active_session_count,
                clonable,
            } => self.open_layout_chooser(
                host,
                has_legacy,
                active_session_count,
                clonable,
                window,
                cx,
            ),
            DaemonMessage::Sessions { sessions } => self.on_sessions(host, &sessions, window, cx),
            DaemonMessage::Scrollback {
                session_id,
                data_b64,
                truncated,
                request_id,
                forwarder_restarted,
            } => self.feed_scrollback(
                host,
                &ScrollbackReply {
                    session_id,
                    data_b64,
                    truncated,
                    request_id,
                    forwarder_restarted,
                },
                cx,
            ),
            DaemonMessage::PtyOutput {
                session_id,
                data_b64,
            } => self.feed_output(&SessionRef::new(host.clone(), session_id), &data_b64, cx),
            DaemonMessage::SessionUpdated {
                session,
                request_id,
            } => self.on_session_updated(
                HostedSession::new(host, &session),
                moved.unwrap_or(false),
                request_id.as_deref(),
                window,
                cx,
            ),
            DaemonMessage::DiscardPreview {
                session_id,
                members,
            } => self.on_discard_preview(host, &session_id, &members, cx),
            DaemonMessage::ShutdownAck {} => self.on_shutdown_ack(cx),
            DaemonMessage::Repos { repos } => self.on_repos(host, &repos, cx),
            msg @ DaemonMessage::Workspaces { .. } => self.on_workspaces(host, &msg, window, cx),
            msg @ DaemonMessage::KeepAwakeStatus { .. } => self.on_keep_awake_status(host, &msg),
            msg @ DaemonMessage::RemoteStatus { .. } => self.on_remote_status(host, msg, cx),
            msg @ DaemonMessage::AgentCommands { .. } => self.on_agent_commands(host, msg, cx),
            // The sidebar has already dropped the session from the host's
            // list, so a pane still showing it is pruned.
            msg @ DaemonMessage::SessionRemoved { .. } if *host != HostKey::Local => {
                self.fold_chat_or_agents(host, msg, cx);
                self.rehost_stranded_panes();
                self.prune_remote_panes();
            }
            other => self.fold_chat_or_agents(host, other, cx),
        }
    }

    /// A fresh repo list from the daemon: the source-control panel drops the
    /// repos that are gone, and the sidebar's containers re-render.
    fn on_repos(&mut self, host: &HostKey, repos: &[RepoEntry], cx: &mut Context<Self>) {
        self.prune_source_control(host, repos);
        self.on_containers_changed(cx);
    }

    /// Shows a daemon's start-up resume report as one toast per host; a
    /// later report from the same host replaces it in place. Returns whether
    /// `msg` was that report.
    fn on_resume_report(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) -> bool {
        let DaemonMessage::ResumeReport {
            resumed,
            left_in_recover,
        } = msg
        else {
            return false;
        };
        let mut toast = notices::resume_report_toast(*resumed, *left_in_recover);
        if let HostKey::Remote(name) = host {
            toast.key = toast.key.map(|key| format!("{key}@{name}"));
        }
        self.push_toast_spec(toast, cx);
        true
    }

    /// Shows the daemon's notices that raise only a toast: the start-up
    /// resume and a session notice. Returns whether `msg` was one.
    fn on_notice_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) -> bool {
        self.on_resume_report(host, msg, cx) || self.on_session_notice(host, msg, cx)
    }

    /// Shows a notice about `host`'s session's terminal as one toast, keyed
    /// by the host and the session; a notice for a session that host does
    /// not list, or of a kind it does not know, raises nothing. Returns
    /// whether `msg` was that notice.
    fn on_session_notice(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) -> bool {
        let DaemonMessage::SessionNotice { session_id, notice } = msg else {
            return false;
        };
        let Some(session) = self.sidebar.session_on(host, session_id) else {
            return true;
        };
        let label = session
            .agent
            .as_ref()
            .and_then(|id| crate::agent_options::descriptor_for(self.sidebar.agents(host), id))
            .map(|descriptor| descriptor.label.clone());
        if let Some(spec) =
            notices::session_notice_toast(host, session_id, label.as_deref(), notice)
        {
            self.push_toast_spec(spec, cx);
        }
        true
    }

    /// A daemon `Error`: the launch-last wait it answers ends here, so the
    /// daemon's report is the only one and its timeout toast never follows.
    /// A refused chat load snaps its panes back to the terminal, with no
    /// toast. A refused transcript follow or gate history request goes no
    /// further.
    fn on_daemon_failure(
        &mut self,
        host: &HostKey,
        failure: DaemonFailure<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = failure.request_id
            && self.on_remote_update_refused(
                host,
                host_update_dialog::UpdateRefusal {
                    request_id: id,
                    message: &failure.message,
                    code: failure.code,
                },
                cx,
            )
        {
            return;
        }
        if let Some(id) = failure.request_id
            && (self.transcript_refused(host, id, failure.code)
                || self.on_gate_history_refused(host, id, failure.code, &failure.message, cx))
        {
            return;
        }
        if let Some(id) = failure.request_id {
            let _ = self.launch_last.take_request(id);
        }
        if self.on_chat_refused(host, &failure.message, failure.request_id, failure.code, cx) {
            return;
        }
        self.on_refusal(host, failure, window, cx);
    }

    /// A daemon refusal: an unrouted one (`None`) while the workspace creator
    /// waits fails a pending create or parse inline there, raising no toast,
    /// and a refused worktrees root (by its `code`) ends that tab's save,
    /// whose message still toasts. A routed refusal (`Some`) answers its own
    /// request: a launch-command refusal of an apply, by its `code`, shows
    /// under its row with no toast, as does a refused default shell; a
    /// preset list's failure shows in the
    /// container menu's preset row with no toast; refused Settings values
    /// end their apply and toast; any other takes the generic path. A
    /// refused Settings save is ended on the host that replied, never on
    /// another host's page.
    fn on_refusal(
        &mut self,
        host: &HostKey,
        failure: DaemonFailure<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let DaemonFailure {
            message,
            request_id,
            code,
        } = failure;
        if request_id.is_none() {
            self.on_worktrees_root_error(host, code, cx);
        }
        let inline = match request_id {
            None => self.on_creator_error(host, &message, cx),
            Some(id) => {
                self.on_agent_setting_refused(host, id, &message, cx);
                self.on_default_shell_refused(host, id, &message, cx)
                    || self.on_summarizer_refused(host, id, &message, cx)
                    || self.on_linear_refused(host, id, code, &message, cx)
                    || self.on_accounts_refused(host, id, &message, cx)
                    || self.on_gates_refused(host, id, &message, cx)
                    || self.on_agent_command_error(host, id, code, &message, cx)
                    || self.on_preset_list_failed(id, &message, cx)
                    || self.on_upload_refused(host, id, &message, cx)
                    || self.on_push_refused(host, id, &message, cx)
            }
        };
        self.repo_remove.disarm();
        if !inline {
            self.on_daemon_error(message, request_id, window, cx);
        }
    }

    /// The registry's workspaces after a broadcast: the panels follow, and
    /// the workspace creator closes on the name it was waiting for, when the
    /// broadcast came from its own host.
    fn on_workspaces(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let DaemonMessage::Workspaces { workspaces } = msg else {
            tracing::warn!("on_workspaces called with a message other than Workspaces");
            return;
        };
        self.on_containers_changed(cx);
        self.settle_workspace_creator(host, workspaces, window, cx);
    }

    /// The daemon asks whether to discard uncommitted changes before a
    /// checkout; the confirm prompt takes it from here.
    fn ask_checkout(
        &mut self,
        repo_id: String,
        branch: String,
        dirty_count: u32,
        request_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = notices::CheckoutAsk::new(repo_id, branch, dirty_count, request_id);
        self.on_checkout_confirm(ask, window, cx);
    }

    /// Hands the message to the cleanup-failed dialog, the worktrees
    /// manager, the Recover dialog, the preset wizard and its launch jobs,
    /// and a spawn config to the Shift-duplicate waiting for it.
    fn on_dialog_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_cleanup_failed_message(host, msg, window, cx);
        self.on_worktrees_message(host, msg, cx);
        self.on_recover_message(host, msg, window, cx);
        self.on_pairing_message(host, msg, window, cx);
        self.on_devices_message(host, msg, window, cx);
        self.on_preset_message(msg, cx);
        self.on_preset_launch_message(msg, window, cx);
        if let DaemonMessage::SpawnConfigReply { session_id, config } = msg {
            self.on_spawn_config(session_id, config.clone(), window, cx);
        }
    }

    /// A new connection: fresh panes, nothing in flight, every dialog, menu
    /// and notice of the old one closed, and the session history asked for
    /// afresh.
    fn on_welcome(&mut self, host: &HostKey, window: &mut Window, cx: &mut Context<Self>) {
        // The new connection lists its dispatch runs afresh, if it lists any.
        self.keep_runs_before_welcome(host);
        // The new connection follows no transcript yet; each held one draws
        // until its reply replaces it.
        self.transcript_follows.retain(|(on, _), _| on != host);
        self.follow_transcripts();
        self.sidebar.forget_runs(host);
        self.lists_since_welcome.remove(host);
        self.forget_uploads_of(host);
        self.reset_host(host, window, cx);
        self.ask_accounts_if_listed(host);
        self.watch_perf_if_tracked(host);
        // A new connection knows nothing yet: it hears the current answer
        // whether or not it changed.
        let active = Self::presence_now(window, cx);
        self.send_presence_to(host, active);
        if *host != HostKey::Local {
            self.ask_history(host);
            self.ask_phone_layouts(host);
            return;
        }
        self.pane_forgets.reset_connection();
        self.reset_recover(window, cx);
        self.reset_devices(window, cx);
        self.ask_pending_devices();
        self.ask_devices();
    }

    /// Follows the transcript of each dispatch run or subagent a pane
    /// follows, with a fresh request id, and unfollows each one no pane
    /// follows any more, dropping what was held of it. A run is followed on
    /// a host that lists dispatch runs, a subagent on any connected host.
    fn follow_transcripts(&mut self) {
        let wanted = self.followed_transcript_keys();
        self.unfollow_transcripts_not_in(&wanted);
        for key in wanted {
            if self.transcript_follows.contains_key(&key) || !self.serves_transcript(&key) {
                continue;
            }
            let request_id = new_request_id();
            self.send_to(
                &key.0,
                ClientMessage::FollowTranscript {
                    source: key.1.to_source(),
                    request_id: Some(request_id.clone()),
                },
            );
            self.transcript_follows.insert(key, Some(request_id));
        }
    }

    /// Unfollows each followed transcript not in `wanted`, dropping what is
    /// held of every one not in it.
    fn unfollow_transcripts_not_in(
        &mut self,
        wanted: &HashSet<(HostKey, transcript_view::TranscriptKey)>,
    ) {
        let gone: Vec<(HostKey, transcript_view::TranscriptKey)> = self
            .transcript_follows
            .keys()
            .filter(|key| !wanted.contains(*key))
            .cloned()
            .collect();
        for key in gone {
            self.transcript_follows.remove(&key);
            let source = key.1.to_source();
            self.send_to(&key.0, ClientMessage::UnfollowTranscript { source });
        }
        self.transcripts.retain(|key, _| wanted.contains(key));
        self.transcripts_unavailable
            .retain(|key| wanted.contains(key));
    }

    /// Whether the host of `key` can be asked to follow it now: a run's
    /// host when it lists dispatch runs, a subagent's when it is connected.
    fn serves_transcript(&self, (host, key): &(HostKey, transcript_view::TranscriptKey)) -> bool {
        let Some(conn) = self.conn_of(host) else {
            return false;
        };
        match key {
            transcript_view::TranscriptKey::Run(_) => {
                conn.supports(protocol::FEATURE_DISPATCH_RUNS)
            }
            transcript_view::TranscriptKey::Subagent { .. }
            | transcript_view::TranscriptKey::RunSubagent { .. } => conn.is_open(),
        }
    }

    /// Folds a followed run's or subagent's transcript or append from
    /// `host`. A reply to another follow than the one waiting is stale and
    /// dropped; a transcript sent unasked replaces the one held; an append
    /// with nothing held is dropped.
    fn on_transcript_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) {
        match msg {
            DaemonMessage::Transcript {
                source,
                entries,
                hidden,
                request_id,
            } => {
                let Some(key) = transcript_view::TranscriptKey::from_source(source) else {
                    return;
                };
                let reply = (entries.clone(), *hidden);
                if self.fold_transcript_reply((host.clone(), key), reply, request_id.as_deref()) {
                    cx.notify();
                }
            }
            DaemonMessage::TranscriptAppend {
                source,
                entries,
                ended,
            } => {
                let Some(key) = transcript_view::TranscriptKey::from_source(source) else {
                    return;
                };
                if let Some(transcript) = self.transcripts.get_mut(&(host.clone(), key)) {
                    transcript.append(entries.clone(), *ended);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    /// Takes `reply`'s entries and hidden count as `key`'s transcript when
    /// a follow of `key` waits for it, or it came unasked (`request_id`
    /// `None`) while `key` is followed; returns whether it was taken.
    fn fold_transcript_reply(
        &mut self,
        key: (HostKey, transcript_view::TranscriptKey),
        reply: (Vec<protocol::ChatEntry>, u32),
        request_id: Option<&str>,
    ) -> bool {
        let Some(pending) = self.transcript_follows.get_mut(&key) else {
            return false;
        };
        if let Some(id) = request_id {
            if pending.as_deref() != Some(id) {
                return false;
            }
            *pending = None;
        }
        self.transcripts_unavailable.remove(&key);
        let (entries, hidden) = reply;
        self.transcripts
            .entry(key)
            .or_default()
            .replace(entries, hidden);
        true
    }

    /// A refusal of `host`'s follow `request_id`: the follow waits no more.
    /// A run gone (`not_found`) keeps the transcript held; any other refusal
    /// of a run, such as an older host's `unsupported_message`, drops it so
    /// the pane shows the run's recent actions. A subagent's refusal keeps
    /// what is held of it, and marks it unavailable when nothing is.
    /// Returns whether it was one.
    fn transcript_refused(&mut self, host: &HostKey, request_id: &str, code: Option<&str>) -> bool {
        let pending = self
            .transcript_follows
            .iter_mut()
            .find(|((on, _), pending)| on == host && pending.as_deref() == Some(request_id));
        let Some((key, pending)) = pending else {
            return false;
        };
        *pending = None;
        let key = key.clone();
        match key.1 {
            transcript_view::TranscriptKey::Run(_) => {
                if code != Some(protocol::error_codes::NOT_FOUND) {
                    self.transcripts.remove(&key);
                }
            }
            transcript_view::TranscriptKey::Subagent { .. }
            | transcript_view::TranscriptKey::RunSubagent { .. } => self.subagent_refused(key),
        }
        true
    }

    /// Whether the owner is at the desk now: the window active and, where the
    /// idle time can be read, input within [`presence::IDLE_LIMIT`].
    fn presence_now(window: &Window, cx: &App) -> bool {
        presence::is_active(window.is_window_active(), presence::idle_reader(cx)())
    }

    /// Reads whether the owner is at the desk and, when the answer changed
    /// since it was last sent, sends it to every connected host that takes
    /// presence reports. A phone reports none, so the at-desk hold reads
    /// only desktops.
    fn report_presence(&mut self, window: &Window, cx: &App) {
        if self.shape == RootShape::Phone {
            return;
        }
        let Some(active) = self.presence.next(Self::presence_now(window, cx)) else {
            return;
        };
        for host in self.connected_hosts() {
            self.send_presence_to(&host, active);
        }
    }

    /// Sends `active` to `host` when its daemon lists
    /// [`protocol::FEATURE_CLIENT_PRESENCE`]; a phone sends nothing.
    fn send_presence_to(&self, host: &HostKey, active: bool) {
        if self.shape == RootShape::Phone {
            return;
        }
        if self
            .conn_of(host)
            .is_some_and(|conn| conn.supports(protocol::FEATURE_CLIENT_PRESENCE))
        {
            self.send_to(host, ClientMessage::ReportPresence { active });
        }
    }

    /// Takes the first presence reading, then re-reads it every
    /// [`presence::RECHECK_EVERY`], so walking away from an active window
    /// flips it; the loop ends with the view.
    fn watch_presence(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.report_presence(window, cx);
        self.presence_timer = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(presence::RECHECK_EVERY)
                    .await;
                // Fails only when the view is gone or this task's window has closed,
                // and the loop with it.
                let checked = Self::update_in_task_window(&this, cx, |root, window, cx| {
                    root.report_presence(window, cx);
                });
                if checked.is_err() {
                    break;
                }
            }
        }));
    }

    /// Whether `host` has sent its session list since its latest `Welcome`,
    /// on a connection still open.
    pub(crate) fn listed_since_welcome(&self, host: &HostKey) -> bool {
        self.lists_since_welcome.contains(host)
    }

    /// Whether `host` has sessions listed in the sidebar, kept across a drop.
    pub(crate) fn holds_sessions(&self, host: &HostKey) -> bool {
        !self.sidebar.sessions_of(host).is_empty()
    }

    /// Whether `host` has sent its session list since the phone app last
    /// came to the foreground, or since launch when it has not left it.
    pub(crate) fn listed_since_foreground(&self, host: &HostKey) -> bool {
        self.lists_since_foreground.contains(host)
    }

    /// The phone app came back to the foreground: every host's list is
    /// stale until it sends a new one, and, in the Desktop tabs order, its
    /// layouts are asked for afresh.
    pub(crate) fn returned_to_foreground(&mut self) {
        self.lists_since_foreground.clear();
        self.ask_every_phone_layout();
    }

    /// Forgets everything remote host `host`'s daemon sent: its sessions,
    /// repos and workspaces, and the panels, history and recoveries that
    /// read them. Sends nothing.
    pub(crate) fn clear_remote_slice(
        &mut self,
        host: &HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_host(host, window, cx);
        self.sidebar.clear_host(host);
        self.seen_sessions.remove(host);
        self.linear_contexts.remove(host);
        self.linear_issues.forget(host);
        if self
            .linear_card
            .as_ref()
            .is_some_and(|anchor| anchor.host == *host)
        {
            self.linear_card = None;
        }
        self.remote_lists_in.remove(host);
        self.lists_since_welcome.remove(host);
        self.reset_dashboard_for_target(host);
        self.reset_costs_for_target(host);
        self.reset_plan_for_target(host);
        self.forget_sc_host(host);
        self.session_history.forget(host);
        self.gates_ui.forget_host(host);
        self.phone_layouts.forget(host);
        self.forget_recoveries_of(host);
        self.refresh_recover();
        self.drop_stale_session_ui(window, cx);
        self.prune_container_row_focus();
        self.prune_preselected_target();
        cx.notify();
    }

    /// The part of a new connection's reset that sends nothing. This PC's:
    /// fresh panes, nothing in flight, and every dialog, menu and notice of
    /// the old connection closed. A remote host's: its agents and its
    /// appearance sends still in flight go, the preset wizard it owns
    /// closes, and only what showed one of its sessions closes; the window's
    /// other dialogs stay.
    fn reset_host(&mut self, host: &HostKey, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_agents(host);
        self.forget_daemon_settings(host);
        self.set_remote_status(host, None, cx);
        self.cwd_workspace_scans
            .retain(|(owner, _), _| owner != host);
        self.agent_tabs.drop_host(host);
        self.reset_preset_launches(host, cx);
        if *host != HostKey::Local {
            self.reset_cleanup_failed(host, window, cx);
            self.close_preset_wizard_of(host, window, cx);
            if let Some(mirrors) = self.mirrors_of_mut(host) {
                mirrors.worktrees_root = None;
            }
            self.pending_appearance.clear_host(host);
            self.drop_stale_session_ui(window, cx);
            return;
        }
        self.reset_panes(cx);
        self.pending_appearance.clear_host(&HostKey::Local);
        self.container_sends.clear();
        self.status.clear();
        self.prefills.clear();
        self.launch_last.clear();
        self.close_spawn_dialog(window, cx);
        self.close_shell_dialog(window, cx);
        self.close_fetch_dialog(window, cx);
        self.close_host_path_prompt(window, cx);
        self.close_workspace_creator(window, cx);
        self.close_preset_wizard_of(&HostKey::Local, window, cx);
        self.launched_highlight.clear();
        self.vscode_suggestions.clear();
        self.close_appearance_editor(window, cx);
        self.close_discard_confirm(window, cx);
        self.close_stash_drop_confirm(window, cx);
        self.reset_session_ui(window, cx);
        self.reset_notices(window, cx);
        self.reset_undo(cx);
        self.tabs.clear_pending_restore();
        self.tabs.clear_armed_creates();
        self.tabs.clear_layout_requests();
        self.pending_arrangement = None;
        self.close_layout_chooser_of(&HostKey::Local, window, cx);
        self.close_host_rebind_of(&HostKey::Local, window, cx);
        // Last but one, after every close above has handed the keyboard
        // down: a remote host's failure still on screen takes it back.
        self.reset_cleanup_failed(&HostKey::Local, window, cx);
        if !self.cleanup_failed.is_empty() {
            self.cleanup_focus.focus(window, cx);
        }
        self.reset_worktrees(window, cx);
    }

    /// Whether `host`'s `session` snapshot moves its appearance, read
    /// against the copy the sidebar still holds of that host's session.
    fn appearance_moved(&self, host: &HostKey, session: &SessionSnapshot) -> bool {
        self.sidebar
            .session_on(host, &session.id)
            .map(|before| before.appearance.clone())
            != Some(session.appearance.clone())
    }

    /// What a message changes against the copy the sidebar still holds:
    /// whether a session snapshot moved its appearance, the discard its exit
    /// calls for, and whether it ended the session's turn. A relist or a
    /// reconnect never ends one.
    fn before_fold(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
    ) -> (Option<bool>, Option<ClientMessage>, bool) {
        match msg {
            DaemonMessage::Welcome { .. } => {
                self.seen_sessions.remove(host);
            }
            DaemonMessage::SessionRemoved { session_id } => {
                self.seen_by(host).remove(session_id);
            }
            DaemonMessage::Sessions { sessions } => {
                *self.seen_by(host) = sessions.iter().map(|s| s.id.clone()).collect();
            }
            DaemonMessage::SessionUpdated { session, .. } => {
                let discard = self.exit_discard(host, session);
                // The sidebar folds this update after, so its agent-up set
                // still holds the old snapshot's answer. A session naming no
                // agent has none to end, so its turn still finishes.
                let up = session.agent.is_none()
                    || crate::sidebar::agent_is_up(session, self.sidebar.label_agents(host));
                let finished =
                    crate::notify::finished(self.sidebar.session(&session.id), session, up);
                self.seen_by(host).insert(session.id.clone());
                return (
                    Some(self.appearance_moved(host, session)),
                    discard,
                    finished,
                );
            }
            _ => {}
        }
        (None, None, false)
    }

    /// The discard of a session with no worktree of its own that `session`
    /// shows just exited by itself, read against the status the sidebar
    /// holds from this connection: there is nothing left to keep.
    fn exit_discard(&self, host: &HostKey, session: &SessionSnapshot) -> Option<ClientMessage> {
        let prev = self
            .sidebar
            .session(&session.id)
            .filter(|_| self.has_seen(host, &session.id))
            .map(|before| before.status);
        (self_exited(prev, session) && !session.has_per_session_worktree).then(|| {
            ClientMessage::DiscardSession {
                session_id: session.id.clone(),
                cleanup: Vec::new(),
            }
        })
    }

    /// The sessions `host`'s connection has had a snapshot of, to update.
    fn seen_by(&mut self, host: &HostKey) -> &mut HashSet<String> {
        self.seen_sessions.entry(host.clone()).or_default()
    }

    /// Whether `host`'s connection has had a snapshot of session `id`.
    fn has_seen(&self, host: &HostKey, id: &str) -> bool {
        self.seen_sessions
            .get(host)
            .is_some_and(|seen| seen.contains(id))
    }

    /// A session's snapshot: every pane showing it refreshes, the size it
    /// resolves to moves with its appearance, and a spawn or a duplicate
    /// answers with it, placed with the host that sent it.
    fn on_session_updated(
        &mut self,
        reply: HostedSession<'_>,
        moved: bool,
        request_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = reply.session;
        let shown = SessionRef::new(reply.host.clone(), session.id.clone());
        let mut flipped = false;
        for view in self.pane_views_of(&shown) {
            view.update(cx, |pane, _| {
                flipped |= pane.update_session(session, self.sidebar.agents(reply.host));
            });
        }
        if flipped {
            self.rebuild_flipped_panes(&shown, cx);
        }
        // The agent running again takes the gutter away: no dot's menu of it
        // stays open to type a command into the agent's prompt.
        self.close_shell_menus_without_gutter(window, cx);
        let own_change = request_id.is_some_and(|request_id| {
            self.pending_appearance
                .answered(reply.host, &session.id, request_id)
        });
        self.attach_waiting_panes(cx);
        if moved {
            self.apply_session_pane_fonts(&session.id, own_change, cx);
        }
        self.place_duplicate(request_id, reply, window, cx);
        self.place_spawn(request_id, reply, window, cx);
        self.follow_agent_runs(window, cx);
        // A shell spawned after the session list, or moved to a new folder by
        // its own cwd report, reveals a folder only its snapshot names.
        self.scan_unseen_cwd_paths();
    }

    /// `host`'s whole session list: its panes refresh from it, the panes
    /// whose session it names attach, each pane re-applies the size it
    /// resolves to, and the session named on the command line is focused.
    /// A remote host's first list since its `Welcome` attaches every
    /// terminal of that host again, on the new connection; a later list on
    /// the same connection re-attaches none.
    fn on_sessions(
        &mut self,
        host: &HostKey,
        sessions: &[SessionSnapshot],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fresh = self.lists_since_welcome.insert(host.clone());
        self.lists_since_foreground.insert(host.clone());
        // The layout home's list gates the wanted session and the pop-outs.
        if *host == HostKey::Local {
            self.sessions_loaded = true;
        } else {
            self.remote_lists_in.insert(host.clone());
            if fresh {
                self.reset_host_panes(host, cx);
            }
        }
        let mut flipped: Vec<SessionRef> = Vec::new();
        for view in self.pane_views_on(host) {
            view.update(cx, |pane, _| {
                if !pane.refresh_sessions(sessions, self.sidebar.agents(host)) {
                    return;
                }
                let Some(id) = pane.session_id() else {
                    return;
                };
                let target = SessionRef::new(host.clone(), id.to_owned());
                if !flipped.contains(&target) {
                    flipped.push(target);
                }
            });
        }
        for target in &flipped {
            self.rebuild_flipped_panes(target, cx);
        }
        self.close_shell_menus_without_gutter(window, cx);
        self.attach_waiting_panes(cx);
        self.apply_pane_fonts(false, cx);
        self.try_wanted_session(window, cx);
        self.follow_agent_runs(window, cx);
        // The prune first, so a restore never opens a pane its forget
        // closes again.
        if *host != HostKey::Local {
            self.rehost_stranded_panes();
            self.prune_remote_panes();
        }
        self.follow_rehosted_session_popouts(cx);
        self.try_restore_popouts(window, cx);
        if *host != HostKey::Local {
            self.restore_awaited_popouts(window, cx);
        }
        self.scan_unseen_cwd_paths();
    }

    /// A key for what is drawn on top: Esc ending a drag, then the
    /// Connections picker (above every other layer, the first-connect
    /// overlay included), then the cleanup-failed dialog. Returns whether
    /// the key goes no further down the chain; it stops propagating only
    /// when one of them took it, so typing in the picker's fields still
    /// reaches them.
    fn on_top_layer_key(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let taken = if self.take_drag_escape() {
            Some(true)
        } else if let Some(taken) = self.on_connection_picker_key(ks, window, cx) {
            Some(taken)
        } else if let Some(taken) = self.on_device_pairing_key(ks, window, cx) {
            Some(taken)
        } else {
            (self.on_start_notice_key(ks, window, cx) || self.on_cleanup_failed_key(ks, window, cx))
                .then_some(true)
        };
        if taken == Some(true) {
            cx.stop_propagation();
        }
        taken.is_some()
    }

    /// Keys the root takes before the panes see them. An Esc that ended a
    /// pane or pill drag ([`Self::intercept_drag_escape`]) goes no further.
    /// The worktree
    /// cleanup-failed dialog, else the exit dialog, else
    /// the first-connect layout chooser, else the run confirm, else a modal
    /// notice, else the delete-worktree confirm, else the spawn
    /// dialog, else the Shell… dialog, while open, holds the focus and takes
    /// every key that reaches this listener (the spawn and Shell… dialogs
    /// let typing through to their text fields); gpui runs keymap
    /// actions before capture listeners, so that holds only while no
    /// key-bound context (a text input) has the focus. Esc drops an armed
    /// tab close (and still reaches the pane).
    fn on_key_capture(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.note_interaction(window);
        let ks = &event.keystroke;
        if self.on_top_layer_key(ks, window, cx) {
            return;
        }
        if self.on_exit_key(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.on_layout_chooser_key(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.on_host_rebind_key(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.on_run_confirm_key(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.on_notice_key(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.on_whats_new_key(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.on_discard_confirm_key(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.on_stash_drop_key(ks, window, cx) || self.on_host_update_dialog_key(ks, window, cx)
        {
            cx.stop_propagation();
            return;
        }
        if self.on_tab_close_key(ks, window, cx) || self.on_pane_ui_key(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if let Some(taken) = self.on_palette_or_pane_dialogs_key(ks, window, cx) {
            if taken {
                cx.stop_propagation();
            }
            return;
        }
        if self.repo_remove.dialog().is_some() {
            self.on_repo_remove_key(ks, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.delete_dialog.is_some() {
            self.on_delete_dialog_key(ks, window, cx);
            cx.stop_propagation();
            return;
        }
        if let Some(taken) = self.on_add_repo_dialogs_key(ks, window, cx) {
            if taken {
                cx.stop_propagation();
            }
            return;
        }
        if let Some(taken) = self.on_path_dialog_key(ks, window, cx) {
            if taken {
                cx.stop_propagation();
            }
            return;
        }
        if self.on_device_dialogs_key(ks, window, cx) || self.on_recover_key(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.worktrees_manager.is_some() {
            self.on_worktrees_manager_key(ks, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.on_settings_layer_key(event, window, cx) {
            return;
        }
        if self.on_plan_menu_key(ks, window, cx)
            || self.on_container_menu_key(ks, window, cx)
            || self.on_link_menu_key(ks, window, cx)
            || self.on_container_row_key(ks, window, cx)
            || self.on_dashboard_toggle_key(ks, event.is_held, window, cx)
        {
            cx.stop_propagation();
            return;
        }
        if ks.key == "escape" {
            self.on_escape_key(ks, window, cx);
            return;
        }
        if self.on_shortcut(ks, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Esc once the window's own handlers passed on it: an armed one-click
    /// Stop takes it first, then a menu or another shortcut, then the Plan
    /// tab's issue detail, then the chat of the active tab's focused pane
    /// while that pane shows one and holds the keyboard.
    fn on_escape_key(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if self.disarm_escape_arms() {
            cx.notify();
            return;
        }
        if self.on_shortcut(ks, window, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.on_plan_detail_escape(ks, window, cx) {
            cx.stop_propagation();
            return;
        }
        if unmodified(ks)
            && self.root_focus.is_focused(window)
            && let Some(session_id) = self.focused_pane_chat_session()
            && self.chat_key(&session_id, CardKey::Escape, cx)
        {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// What a network event may have taken away: the accounts chip, whose
    /// popover closes with it, and a draft's Clear, whose arm drops with it.
    fn drop_what_an_event_took(&mut self) {
        self.close_accounts_without_chip();
        self.keep_draft_clear_arms();
    }

    /// Esc's one-click arms: a header Stop, a tab close, a container
    /// removal's armed row, the Detached banner's Stop all and a chat
    /// draft's Clear. Returns whether one was dropped.
    pub(crate) fn disarm_escape_arms(&mut self) -> bool {
        let tab_close = self.tabs.close_confirm.disarm();
        let remove_armed = self.repo_remove.disarm();
        let detached_stop_all = self.detached_stop_all.disarm();
        let run_stop = self.disarm_run_stop();
        let draft_clear = self.disarm_draft_clear();
        self.confirm.disarm()
            || tab_close
            || remove_armed
            || detached_stop_all
            || run_stop
            || draft_clear
    }

    /// The keys a focused container row takes: Up and Down move the row
    /// focus, Enter and Space fold the row, Shift+F10 and the Menu key open
    /// its context menu, and Escape hands the keyboard back to the
    /// terminal. `false` when the sidebar does not hold the
    /// keyboard or no row is focused, so the keys reach the terminal.
    fn on_container_row_key(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.sidebar_focus.is_focused(window) || self.row_focus.is_none() {
            return false;
        }
        self.prune_container_row_focus();
        let Some(key) = self.row_focus.clone() else {
            return false;
        };
        match ks.key.as_str() {
            "up" | "down" => {
                let keys: Vec<String> = self
                    .sidebar_containers()
                    .into_iter()
                    .map(|container| container.key)
                    .collect();
                let delta = if ks.key == "down" { 1 } else { -1 };
                if let Some(next) = crate::sidebar::move_row_focus(&keys, Some(&key), delta) {
                    if next != key {
                        self.preselected_target = None;
                    }
                    self.row_focus = Some(next);
                    cx.notify();
                }
                true
            }
            "enter" | "space" => {
                self.toggle_container(&key);
                cx.notify();
                true
            }
            "f10" | "menu" if crate::session_menu::is_menu_key(ks) => {
                self.open_container_menu_by_key(&key, window, cx);
                true
            }
            "escape" => {
                self.row_focus = None;
                self.focus_active_pane(window, cx);
                true
            }
            _ => false,
        }
    }

    /// While the jump palette, the Move panes dialog or a creator dialog
    /// is open (in that order), it has the key: `Some` of whether it took
    /// it; `None` with none of them open.
    fn on_palette_or_pane_dialogs_key(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        if self.quick_jump.is_some() {
            Some(self.on_quick_jump_key(ks, window, cx))
        } else if self.pane_ui.move_panes.is_some() {
            Some(self.on_move_panes_key(ks, window, cx))
        } else if self.creator_dialog_open() {
            Some(self.on_creator_dialogs_key(ks, window, cx))
        } else {
            None
        }
    }

    /// The root's own keys; returns whether `ks` was one. Esc closes a
    /// context menu or the flyout. Ctrl+B toggles the sidebar and Ctrl+N
    /// opens the spawn dialog only when no terminal and no tab rename has
    /// the keyboard; in a terminal they are the PTY's 0x02 and 0x0e.
    /// Ctrl+Shift+N opens the spawn dialog from anywhere.
    fn on_shortcut(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ctrl_only = ks.modifiers.control && !ks.modifiers.shift && !ks.modifiers.alt;
        let here = window.window_handle().window_id();
        if self.tab_menu.is_some() && ks.key == "escape" {
            self.close_tab_menu(window, cx);
        } else if self.menu.is_some()
            && self.overlays.shows(Overlay::SessionMenu, here)
            && ks.key == "escape"
        {
            self.close_session_menu(window, cx);
        } else if self.container_menu.is_some() && ks.key == "escape" {
            self.close_container_menu(window, cx);
        } else if self.dispatch_menu.is_some() && ks.key == "escape" {
            self.close_dispatch_menu(window, cx);
        } else if self.version_menu_open() && ks.key == "escape" {
            self.close_version_menu(cx);
        } else if self.perf_menu_open() && ks.key == "escape" {
            self.close_perf_menu(cx);
        } else if self.sidebar_more_open() && ks.key == "escape" {
            self.close_more_menu(window, cx);
        } else if self.host_menu.is_some() && ks.key == "escape" {
            self.close_host_menu(window, cx);
        } else if self.shell_menu.is_some()
            && self.overlays.shows(Overlay::ShellMenu, here)
            && ks.key == "escape"
        {
            self.close_shell_menu(window, cx);
        } else if self.link_menu.is_some()
            && self.overlays.shows(Overlay::LinkMenu, here)
            && ks.key == "escape"
        {
            self.close_link_menu(window, cx);
        } else if self.gate_log_outline_open(here) && ks.key == "escape" {
            self.close_gate_log_outline(here, cx);
        } else if self.sc_picker_open && ks.key == "escape" {
            self.close_sc_picker(window, cx);
        } else if self.changes.file_menu.is_some() && ks.key == "escape" {
            self.close_sc_file_menu(window, cx);
        } else if (self.flyout_open || self.accounts_popover_open()) && ks.key == "escape" {
            self.close_flyout();
        } else if self.on_gate_log_find_key(ks, window, cx) {
            cx.notify();
        } else if let Some(key) = font_key(ks) {
            self.close_shell_menu(window, cx);
            self.on_font_key(key, cx);
        } else if ctrl_only && ks.key == "b" && self.outside_terminal(window, cx) {
            self.toggle_sidebar(window, cx);
        } else if ctrl_only && ks.key == "," {
            self.open_settings(window, cx);
        } else if let Some(key) = keys::pane_view_key(ks) {
            self.focused_pane_view_key(key, window, cx);
        } else if self.is_spawn_shortcut(ks, window, cx) {
            self.open_spawn_dialog(crate::spawn_view::SpawnEntry::Toolbar, window, cx);
        } else if is_quick_jump_key(ks) {
            self.open_quick_jump(window, cx);
        } else {
            return self.on_tab_shortcut(ks, window, cx);
        }
        true
    }

    /// A font-size shortcut: Ctrl+`=`/`+`/`-` steps the focused session's
    /// size, with Shift the active tab's override, and Ctrl+0 clears both.
    /// The pane follows the session's change when the daemon echoes it.
    /// While the active tab is popped out, they do nothing.
    fn on_font_key(&mut self, key: FontKey, cx: &mut Context<Self>) {
        match key {
            // The card a popped tab leaves stands in for its panes: the
            // shortcuts there have no pane or tab to act on.
            _ if self
                .tabs
                .active_id()
                .is_some_and(|id| self.is_tab_popped(id)) => {}
            FontKey::Session(step) => self.step_session_font(step, cx),
            FontKey::Tab(step) => {
                if let Some(tab_id) = self.tabs.active_id().map(str::to_owned) {
                    self.bump_tab_font(&tab_id, step, cx);
                }
            }
            FontKey::Clear => self.clear_font_overrides(cx),
        }
    }

    /// Sends the focused pane's session the next size, keeping its other
    /// appearance fields. The step starts from the size the session
    /// resolves to without its tab's override — a tab's size is the tab
    /// level's to change — and from the size a press already sent while the
    /// daemon has not echoed it, so a held key does not lose steps. At a
    /// clamp limit nothing goes out.
    fn step_session_font(&mut self, step: f32, cx: &mut Context<Self>) {
        let Some(pane_id) = self.focused_pane() else {
            return;
        };
        let Some(session_id) = self.pane_session(&pane_id) else {
            return;
        };
        let host = self.slot_host(&pane_id);
        let Some(own) = self.effective_appearance_on(&host, &session_id) else {
            return;
        };
        let Some(resolved) = self.sidebar.appearance_with(&session_id, &own) else {
            return;
        };
        let Some(next) = fonts::stepped(resolved.font_size.value, step) else {
            return;
        };
        let change = AppearanceChange::font_size(Some(font_size_to_u16(next)));
        self.send_session_appearance_on(&host, &session_id, &own, &change);
        cx.notify();
    }

    /// `session_id`'s effective appearance on the host that lists it; see
    /// [`Self::effective_appearance_on`].
    pub(crate) fn effective_appearance(&self, session_id: &str) -> Option<AppearanceOverrides> {
        self.effective_appearance_on(&self.host_of_session(session_id), session_id)
    }

    /// `host`'s session `session_id`'s stored appearance with each change
    /// sent to it and not yet answered over it, in order; `None` for a
    /// session that host does not list.
    pub(crate) fn effective_appearance_on(
        &self,
        host: &HostKey,
        session_id: &str,
    ) -> Option<AppearanceOverrides> {
        let stored = &self.sidebar.session_on(host, session_id)?.appearance;
        Some(self.pending_appearance.overlay(host, session_id, stored))
    }

    /// Sends `own` with `change` over it to `session_id` on the host that
    /// lists it; see [`Self::send_session_appearance_on`].
    pub(crate) fn send_session_appearance(
        &mut self,
        session_id: &str,
        own: &AppearanceOverrides,
        change: &AppearanceChange,
    ) {
        let host = self.host_of_session(session_id);
        self.send_session_appearance_on(&host, session_id, own, change);
    }

    /// Sends `host`'s session `session_id` `own` (its effective appearance)
    /// with `change` over it, and holds `change` in flight until that host
    /// answers its request.
    pub(crate) fn send_session_appearance_on(
        &mut self,
        host: &HostKey,
        session_id: &str,
        own: &AppearanceOverrides,
        change: &AppearanceChange,
    ) {
        let appearance = change.apply_to(own);
        let request_id = new_request_id();
        self.pending_appearance
            .push(host, session_id, request_id.clone(), change.clone());
        self.send_to(
            host,
            ClientMessage::SetSessionAppearance {
                session_id: session_id.to_owned(),
                appearance,
                request_id: Some(request_id),
            },
        );
    }

    /// Whether `request_id` answers an appearance send, which the daemon
    /// refused: the send stops overlaying later ones, and a toast says so.
    fn refuse_appearance(
        &mut self,
        request_id: Option<&str>,
        detail: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if !request_id.is_some_and(|id| self.pending_appearance.refused(id)) {
            return false;
        }
        tracing::warn!("the daemon refused an appearance change: {detail}");
        self.push_toast(
            ToastKind::Error,
            APPEARANCE_FAILED_TITLE,
            Some(detail.to_owned()),
            cx,
        );
        true
    }

    /// Clears the focused session's size and the active tab's override, so
    /// both fall back to the container's and the app's. A level that is
    /// already clear sends and saves nothing.
    fn clear_font_overrides(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        let target = self.focused_pane().and_then(|pane_id| {
            let session_id = self.pane_session(&pane_id)?;
            Some((self.slot_host(&pane_id), session_id))
        });
        if let Some((host, session_id)) = target
            && let Some(own) = self.effective_appearance_on(&host, &session_id)
            && own.terminal_font_size.is_some()
        {
            self.send_session_appearance_on(
                &host,
                &session_id,
                &own,
                &AppearanceChange::font_size(None),
            );
            changed = true;
        }
        let tab_id = self.tabs.active_id().map(str::to_owned);
        if let Some(tab_id) = tab_id
            && self.sidebar.clear_tab_font_size(&tab_id)
        {
            changed = true;
        }
        if changed {
            self.apply_pane_fonts(true, cx);
            self.schedule_ui_save(cx);
            cx.notify();
        }
    }

    /// Neither a terminal nor a tab rename has the keyboard.
    fn outside_terminal(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.renaming.is_none() && !self.terminal_focused(window, cx)
    }

    /// Ctrl+Shift+N anywhere, or Ctrl+N outside the terminals.
    fn is_spawn_shortcut(&self, ks: &Keystroke, window: &Window, cx: &Context<Self>) -> bool {
        let mods = &ks.modifiers;
        if !mods.control || mods.alt || mods.platform || !ks.key.eq_ignore_ascii_case("n") {
            return false;
        }
        mods.shift || self.outside_terminal(window, cx)
    }

    /// A press anywhere that did not stop at a tab's close button, a session
    /// action's confirm, a container menu's Remove row or a chat draft's
    /// Clear drops what they armed.
    fn on_any_mouse_down(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let tab_close = self.tabs.close_confirm.disarm();
        let remove_armed = self.repo_remove.disarm();
        let run_stop = self.disarm_run_stop();
        let draft_clear = self.disarm_draft_clear();
        if self.confirm.disarm() || tab_close || remove_armed || run_stop || draft_clear {
            cx.notify();
        }
    }

    /// The footer's text: the last problem, or nothing when there is none.
    fn footer_status(&self) -> String {
        self.status.clone()
    }

    /// The name the sidebar shows for a session, or its id when unknown.
    /// A session's label reads its own host's agents.
    fn session_label(&self, id: &str) -> String {
        self.sidebar.find_session(id).map_or_else(
            || id.to_owned(),
            |(host, session)| {
                crate::sidebar::display_label(session, self.sidebar.label_agents(&host))
            },
        )
    }
}

/// What a font-size keystroke asks for.
#[derive(Debug, Clone, Copy)]
enum FontKey {
    /// Step the focused session's size by this much.
    Session(f32),
    /// Step the active tab's override by this much.
    Tab(f32),
    /// Clear the focused session's size and the active tab's override.
    Clear,
}

/// Whether `msg` can change what the source-control panel or the rail's badge
/// reads: the connection, the repo registry or a session. Tab changes seed on
/// their own path.
fn moves_source_control_inputs(msg: &DaemonMessage) -> bool {
    matches!(
        msg,
        DaemonMessage::Welcome { .. }
            | DaemonMessage::Repos { .. }
            | DaemonMessage::Sessions { .. }
            | DaemonMessage::SessionUpdated { .. }
            | DaemonMessage::SessionRemoved { .. }
    )
}

/// Whether `keystroke` is the jump palette's key: Ctrl+Shift+P, and on macOS
/// Cmd+Shift+P too; Alt held, or Ctrl and Cmd together, is not.
pub(crate) fn is_quick_jump_key(keystroke: &Keystroke) -> bool {
    let m = keystroke.modifiers;
    if !keystroke.key.eq_ignore_ascii_case("p") || !m.shift || m.alt {
        return false;
    }
    let ctrl = m.control && !m.platform;
    let cmd = cfg!(target_os = "macos") && m.platform && !m.control;
    ctrl || cmd
}

/// Whether `ks` has no modifier held: a bare key press.
fn unmodified(ks: &Keystroke) -> bool {
    let m = ks.modifiers;
    !m.control && !m.alt && !m.shift && !m.platform && !m.function
}

/// The font-size shortcut `ks` is, if any: Ctrl with `=` (or the `+` Shift
/// types on a US layout) and `-` (or the `_` it shifts to), and Ctrl+0.
/// Shift makes a step act on the tab's override; Ctrl+Shift+0 is nothing.
fn font_key(ks: &Keystroke) -> Option<FontKey> {
    let m = ks.modifiers;
    if !m.control || m.alt || m.platform {
        return None;
    }
    let step = match ks.key.as_str() {
        "=" | "+" => 1.0,
        "-" | "_" => -1.0,
        "0" if !m.shift => return Some(FontKey::Clear),
        _ => return None,
    };
    Some(if m.shift {
        FontKey::Tab(step)
    } else {
        FontKey::Session(step)
    })
}

/// `size`, already clamped to the range, as the wire's whole pixel count.
fn font_size_to_u16(size: f32) -> u16 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the resolver clamps the size to 8..=32"
    )]
    let size = size as u16;
    size
}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "driver")]
        driver::registry::begin_frame(window, cx);
        // Every row below reads this root's search hit, and only this
        // root's.
        self.publish_search_hit(cx);
        // Tab switches and renames made here change the title without a
        // daemon message.
        self.refresh_window_title(window, cx);
        // A daemon echo or a re-read can take the focused Settings control
        // out of the ring; the keyboard moves on from its place.
        self.keep_settings_keyboard(window, cx);
        // A pane, pill or sidebar row drag gpui ended on a release no
        // listener took (a modal over the window swallows it) leaves nothing
        // behind to mistake a later drag for it: no payload, no overlay, no
        // mark.
        if !cx.has_active_drag() {
            self.clear_drag_state();
        }
        // Before any pane header is built: they read which tip shows. No
        // pane hidden since the last frame keeps a hover or the card.
        self.settle_panes_for_frame(cx);
        self.arm_live_times(cx);
        let footer = self.conn().footer(self.sidebar.local_sessions().len());
        let flyout = self.flyout_layers(window, cx);
        let overlay = self.connecting_overlay_layer(footer.dot, cx);
        // The quit's walk draws its confirm above the exit dialog.
        let delete_dialog = self.delete_dialog_layer(cx);
        let (delete_under, delete_over) = if self.exit_walk_confirm_open() {
            (None, delete_dialog)
        } else {
            (delete_dialog, None)
        };
        let repo_remove_layer = self.repo_remove_layer(cx);
        let workspace_creator_layer = self.workspace_creator_layer(cx);
        let vscode_prompt_layer = self.vscode_prompt_layer(cx);
        let here = window.window_handle().window_id();

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font_family(fonts::ui_family(cx))
            .font_weight(fonts::ui_weight(cx, gpui::FontWeight::NORMAL))
            .track_focus(&self.root_focus)
            // Before the app's own keys, which may stop the key: a key may
            // open a dialog or a menu, and a pane header tip must not stay
            // above it.
            .capture_key_down(cx.listener(|this, _: &KeyDownEvent, _, cx| {
                if this.header_tips.press() {
                    cx.notify();
                }
            }))
            .capture_key_down(cx.listener(Self::on_key_capture))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.note_interaction(window);
                // Before any control can stop the press: a pane header tip
                // goes on a press anywhere in the window.
                if this.header_tips.press() {
                    cx.notify();
                }
            }))
            .on_any_mouse_down(cx.listener(Self::on_any_mouse_down))
            .on_mouse_move(cx.listener(Self::on_drag_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_drag_end))
            .child(self.main_row(window, cx))
            .child(self.footer_bar(&footer, cx))
            // The need-you band, over the app while a spec's probe is on;
            // nothing draws it in the product until RT-501 mounts it.
            .children(self.dashboard_band_layer(cx))
            .children(self.session_menu_layer(here, cx).into_iter().flatten())
            .children(self.shell_menu_layer(here, cx).into_iter().flatten())
            .children(self.link_menu_layer(here, cx).into_iter().flatten())
            .children(self.tab_menu_layer(cx).into_iter().flatten())
            .children(self.pane_menu_layers(here, cx))
            .children(self.sidebar_and_plan_menu_layers(cx))
            .children(self.sidebar_toolbar_menu_layers(cx))
            .children(self.footer_menu_layers(cx))
            .children(self.sc_picker_layer())
            .children(self.sc_file_menu_layer(cx).into_iter().flatten())
            .children(flyout.into_iter().flatten())
            // Above the flyout's backdrop, so the chip's tooltip is reachable
            // while the flyout is open: its own copy button has no other
            // confirmation to show.
            .children(self.chip_layer(crate::fonts::ui_text_size(cx), &theme(cx)))
            .children(self.spawn_dialog_layers(cx))
            .children(self.quick_jump_layer(cx))
            .children(self.shell_dialog_layer(cx))
            .children(self.fetch_dialog_layer(cx))
            .children(self.host_path_prompt_layer(cx))
            .children(self.appearance_editor_layer(window, cx))
            .children(self.settings_layer(window, cx))
            .children(self.account_remove_confirm_layer(cx))
            .children(self.themes_layer(window, cx))
            .children(self.whats_new_layer(cx))
            .children(self.worktrees_manager_layer(window, cx))
            .children(self.recover_layer(window, cx))
            .children(self.pairing_layer(cx))
            .children(self.device_block_layer(cx))
            .children(self.close_dialog_layers(here, cx))
            .children(self.move_panes_layer(cx))
            .children(delete_under)
            .children(repo_remove_layer)
            .children(workspace_creator_layer)
            .children(self.preset_wizard_layer(cx))
            .children(vscode_prompt_layer)
            .children(self.discard_confirm_layer(cx))
            .children(self.stash_drop_layer(cx))
            .children(self.host_update_dialog_layer(cx))
            .children(self.notice_layers(cx))
            .children(self.toast_layer(here, cx))
            .children(self.undo_layer(window, cx))
            .children(self.run_confirm_layer(cx))
            .children(self.layout_dialog_layers(cx))
            .children(self.exit_layer(cx))
            .children(delete_over)
            .children(self.cleanup_failed_layer(window, cx))
            .children(self.start_notice_layer(cx))
            .children(overlay)
            .children(self.device_pairing_layer(cx))
            .children(self.connection_picker_layer(window, cx))
    }
}

/// A fresh id for a request whose reply the client matches to it.
pub(crate) fn new_request_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A handle a press starts dragging: a vertical line between side-by-side
/// parts, or a horizontal one between stacked parts.
fn drag_handle(
    id: impl Into<ElementId>,
    vertical_line: bool,
    active: bool,
    t: &UiTheme,
) -> Stateful<Div> {
    let handle = div()
        .id(id)
        .flex_none()
        .bg(gpui::rgb(t.border))
        .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
        .when(active, move |handle| handle.bg(gpui::rgb(t.hover_bg)));
    if vertical_line {
        handle
            .w(px(DIVIDER_WIDTH))
            .h_full()
            .cursor(CursorStyle::ResizeLeftRight)
    } else {
        handle
            .h(px(DIVIDER_WIDTH))
            .w_full()
            .cursor(CursorStyle::ResizeUpDown)
    }
}

impl RootView {
    /// The bottom bar: the Connections button, the daemon pill, the status
    /// counts, then the status text (a problem, if any), right-aligned and
    /// the first to truncate, then the update notice, else the client's version.
    fn footer_bar(&self, footer: &Footer, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let connections = div()
            .id("footer-connections")
            .driver_id(|| "footer-connections".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .h(ui_px(cx, FOOTER_PILL_HEIGHT))
            .px(px(9.0))
            .rounded(ui_px(cx, FOOTER_PILL_HEIGHT) / 2.0)
            .border_1()
            .border_color(gpui::rgb(t.line_strong))
            .text_size(ui_px(cx, FOOTER_PILL_TEXT_SIZE))
            .cursor_pointer()
            .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
            .child("Connections")
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_connection_picker(window, cx);
            }));
        let text = footer.pill();
        let mut counts = status_counts(self.sidebar.sessions_with_agent_up(), |id| {
            self.sidebar.is_unseen(id)
        });
        counts.need_you = dashboard::needs_you_count(counts.need_you, self.fleet_blocked_now());
        let pill = div()
            .id("daemon-pill")
            .driver_id(|| "daemon-pill".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.0))
            .h(ui_px(cx, FOOTER_PILL_HEIGHT))
            .px(px(9.0))
            .rounded(ui_px(cx, FOOTER_PILL_HEIGHT) / 2.0)
            .border_1()
            .border_color(gpui::rgb(t.line_strong))
            .text_size(ui_px(cx, FOOTER_PILL_TEXT_SIZE))
            .cursor_pointer()
            .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
            .when(self.flyout_open, move |pill| pill.bg(gpui::rgb(t.hover_bg)))
            .child(status_dot(footer.dot, &t))
            .child(tagged_text("daemon-pill", text))
            .tooltip(tooltip(footer.tooltip.clone()))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.toggle_flyout();
                cx.notify();
            }));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(FOOTER_GAP))
            .px(px(12.0))
            .h(ui_px(cx, FOOTER_HEIGHT))
            .bg(gpui::rgb(t.sunken))
            .border_t_1()
            .border_color(gpui::rgb(t.border))
            .text_size(ui_px(cx, FOOTER_TEXT_SIZE))
            .text_color(gpui::rgb(t.text_2))
            .child(connections)
            .child(pill)
            .children(self.hosts_online().map(|text| hosts_online_item(text, cx)))
            .children(self.gates_strip(cx))
            .children(self.perf_pills_view(cx))
            .children(
                counts
                    .spans()
                    .into_iter()
                    .map(|span| footer_count(span, &theme(cx))),
            )
            .child({
                let status = self.footer_status();
                ellipsis::truncating("footer-status", StyledText::new(status.clone()))
                    .id("footer-status")
                    .driver_id(|| "footer-status".to_owned())
                    .flex_1()
                    .text_right()
                    .when(!status.is_empty(), |line| line.tooltip(tooltip(status)))
            })
            .children(self.accounts_chip(cx))
            .children(self.update_footer(cx))
            .children(self.version_footer(cx))
    }

    /// The open footer flyout over its backdrop: the daemon flyout or the
    /// accounts popover, which share the backdrop; at most one is open.
    fn flyout_layers(&self, window: &Window, cx: &mut Context<Self>) -> Option<[AnyElement; 2]> {
        let layer = if self.flyout_open {
            self.flyout(cx)
        } else if self.accounts_popover_open() {
            self.accounts_popover(window, cx)
        } else {
            return None;
        };
        Some([flyout_backdrop(cx).into_any_element(), layer])
    }

    /// The troubleshooting flyout above the pill: details, files, control.
    fn flyout(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let manages_daemon = self.capabilities().manages_daemon();
        let rows = flyout_rows(
            self.conn(),
            self.handshake(),
            self.sidebar.local_sessions().len(),
        );
        let labels: Vec<&'static str> = rows.iter().map(|(label, _)| *label).collect();
        let details = div()
            .driver_id(move || format!("flyout-details={}", labels.join("|")))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(
                rows.into_iter()
                    .map(|(label, value)| detail_row(label, value, &t)),
            )
            .when(manages_daemon, |details| {
                details.child(self.handshake_row(cx))
            });
        popover_frame(crate::fonts::ui_text_size(cx), "daemon-flyout", &theme(cx))
            .absolute()
            .left(px(PADDING))
            .bottom(ui_px(cx, FOOTER_HEIGHT) + px(4.0))
            // Capped at a window-edge width; its rows wrap.
            .w(px(400.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(10.0))
            .child(
                div()
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                    .child("Daemon"),
            )
            .child(details)
            .child(self.files_section(manages_daemon, &theme(cx)))
            .child(self.control_section(manages_daemon, cx))
            .into_any_element()
    }

    /// The "Handshake file" row with its copy button. The button keeps its
    /// label and the copy answers with the chip, which draws over the flyout.
    fn handshake_row(&self, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let button = action_button("copy-handshake", "copy", t.text, self.paths.is_ok(), &t);
        let button = match &self.paths {
            Ok(paths) => {
                let path = paths.handshake.display().to_string();
                button.tooltip(tooltip(path.clone())).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.copy_to_clipboard(&path, cx);
                    },
                ))
            }
            Err(_) => button,
        };
        detail_row("Handshake file", button, &t)
    }

    /// "Logs & files": open the logs, reveal the config folder; disabled with
    /// the error when the config dir could not be resolved. `daemon.log`
    /// shows only with `daemon_log`, as a remote host's log is not here.
    fn files_section(&self, daemon_log: bool, t: &UiTheme) -> Div {
        let section = flyout_section("Logs & files", t);
        match &self.paths {
            Ok(paths) => section
                .when(daemon_log, |section| {
                    section.child(open_button(
                        "open-daemon-log",
                        "Open daemon.log",
                        &paths.daemon_log,
                        t,
                    ))
                })
                .child(open_button(
                    "open-native-log",
                    "Open native.log",
                    &paths.native_log,
                    t,
                ))
                .child({
                    let dir = paths.config_dir.clone();
                    action_button("reveal-config", "Reveal config folder", t.text, true, t)
                        .on_click(move |_, _, cx| cx.reveal_path(&dir))
                }),
            Err(err) => section
                .when(daemon_log, |section| {
                    section.child(action_button(
                        "open-daemon-log",
                        "Open daemon.log",
                        t.text,
                        false,
                        t,
                    ))
                })
                .child(action_button(
                    "open-native-log",
                    "Open native.log",
                    t.text,
                    false,
                    t,
                ))
                .child(action_button(
                    "reveal-config",
                    "Reveal config folder",
                    t.text,
                    false,
                    t,
                ))
                .child(div().text_color(gpui::rgb(t.danger)).child(err.clone())),
        }
    }

    /// "Control": restart, and the two-click stop only with `stop`.
    fn control_section(&self, stop: bool, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let armed = self.stop.armed;
        flyout_section("Control", &theme(cx))
            .child(
                action_button("restart-daemon", RESTART_LABEL, t.text, true, &t).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.restart();
                        cx.notify();
                    }),
                ),
            )
            .when(stop, |section| {
                section.child(
                    action_button("stop-daemon", self.stop.label(), t.danger, true, &t)
                        .when(armed, move |button| button.bg(gpui::rgb(t.danger_bg)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.click_stop();
                            cx.notify();
                        })),
                )
            })
    }
}

/// A transparent full-window layer under the flyout; a click on it (the pill
/// included) closes the flyout.
fn flyout_backdrop(cx: &mut Context<RootView>) -> Stateful<Div> {
    div()
        .id("flyout-backdrop")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .on_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.close_flyout();
            cx.stop_propagation();
            cx.notify();
        }))
}

/// The footer's muted `{n}/{m} hosts online` item beside This PC's pill;
/// a click opens Connections.
fn hosts_online_item(text: String, cx: &mut Context<RootView>) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id("footer-hosts")
        .driver_id(|| "footer-hosts".to_owned())
        .flex_none()
        .text_color(gpui::rgb(t.muted))
        .cursor_pointer()
        .hover(move |style| style.text_color(gpui::rgb(t.text)))
        .child(tagged_text("footer-hosts", text))
        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
            this.open_connection_picker(window, cx);
        }))
}

impl RootView {
    /// This PC's connecting overlay while its daemon has not first
    /// connected: a banner when a remote host is connected, else the scrim.
    fn connecting_overlay_layer(
        &self,
        dot: DotKind,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let text = self.conn().overlay()?;
        let remote = self
            .connected_hosts()
            .iter()
            .any(|host| *host != HostKey::Local);
        let form = if remote {
            OverlayForm::Banner
        } else {
            OverlayForm::Scrim
        };
        Some(connecting_overlay(text, dot, form, cx))
    }
}

/// How the connecting overlay draws while This PC's daemon first connects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OverlayForm {
    /// No remote host is connected: a scrim over the whole window, which
    /// takes every click, with the card centred on it.
    Scrim,
    /// A remote host is connected: a banner floating at the top centre with
    /// no scrim, so the rest of the window still takes clicks.
    Banner,
}

/// The overlay shown until This PC's daemon first connects: a status dot,
/// the connecting text, a restart link and a Connections link (the overlay
/// covers the footer's button). With no remote host connected it is a card
/// on a full-window scrim; with one connected it is a banner at the top of
/// the window that blocks clicks only on itself.
fn connecting_overlay(
    text: &'static str,
    dot: DotKind,
    form: OverlayForm,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let t = theme(cx);
    let restart = div()
        .id("overlay-restart")
        .text_size(ui_px(cx, UI_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .cursor_pointer()
        .hover(move |style| style.text_color(gpui::rgb(t.text)))
        .child(tagged_text("overlay-restart", RESTART_LABEL))
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.restart();
            cx.notify();
        }));
    let connections = div()
        .id("overlay-connections")
        .driver_id(|| "overlay-connections".to_owned())
        .text_size(ui_px(cx, UI_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .cursor_pointer()
        .hover(move |style| style.text_color(gpui::rgb(t.text)))
        .child("Connections")
        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
            this.open_connection_picker(window, cx);
        }));
    let links = div()
        .flex()
        .items_center()
        .gap(px(16.0))
        .child(restart)
        .child(connections);
    let pieces = [
        status_dot(dot, &t),
        tagged_text("connecting-overlay", text)
            .text_color(gpui::rgb(t.text))
            .into_any_element(),
        links.into_any_element(),
    ];
    let root = div()
        .id("connecting-overlay")
        .driver_id(|| "connecting-overlay".to_owned())
        .absolute()
        .left_0();
    match form {
        OverlayForm::Scrim => overlay_scrim(root, pieces, &t),
        OverlayForm::Banner => overlay_banner(root, pieces, &t),
    }
}

/// The overlay's `pieces` in a centred card on a scrim that fills the
/// window and takes every click.
fn overlay_scrim(root: Stateful<Div>, pieces: [AnyElement; 3], t: &UiTheme) -> Stateful<Div> {
    let card = div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(16.0))
        .px(px(40.0))
        .py(px(32.0))
        // A window-edge width; the overlay's text wraps.
        .min_w(px(360.0))
        .bg(gpui::rgb(t.modal))
        .border_1()
        .border_color(gpui::rgb(t.modal_edge))
        .rounded(px(MODAL_RADIUS))
        .children(pieces);
    root.top_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::rgba(t.scrim))
        .occlude()
        .child(card)
}

/// The overlay's `pieces` in a row on a banner floating at the top centre,
/// wrapping onto more rows in a narrow window; only the banner takes clicks,
/// the window around it still does.
fn overlay_banner(root: Stateful<Div>, pieces: [AnyElement; 3], t: &UiTheme) -> Stateful<Div> {
    let banner = div()
        .flex()
        .items_center()
        .gap(px(16.0))
        .px(px(16.0))
        .py(px(8.0))
        .bg(gpui::rgb(t.modal))
        .border_1()
        .border_color(gpui::rgb(t.modal_edge))
        .rounded(px(MODAL_RADIUS))
        // A narrow window wraps the pieces onto more rows rather than
        // pushing the banner past its edges.
        .flex_wrap()
        .justify_center()
        .gap_y(px(8.0))
        .max_w(gpui::relative(1.0))
        .occlude()
        .children(pieces);
    root.top(px(8.0))
        .w_full()
        .px(px(16.0))
        .flex()
        .justify_center()
        .child(banner)
}

/// One of the footer's status counts: its glyph, then its text, tagged
/// `footer-count-<kind>`.
fn footer_count(span: CountSpan, t: &UiTheme) -> Div {
    let name = span.kind.name();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .driver_id(move || format!("footer-count-{name}"))
        .child(glyph_view(
            span.kind.glyph(t),
            GlyphSize::Footer,
            &format!("footer-glyph-{name}"),
            t,
        ))
        .child(span.text)
}

/// The status dot: pulsing while pending, dimmed when stopped.
fn status_dot(dot: DotKind, t: &UiTheme) -> AnyElement {
    let color = gpui::rgb(dot_color(dot, t));
    let base = div().flex_none().size(px(STATUS_DOT_SIZE));
    let filled = |base: Div| base.rounded_full().bg(color);
    match dot {
        DotKind::Pending => base
            .flex()
            .items_center()
            .justify_center()
            .child(pulsing_dot(color))
            .into_any_element(),
        DotKind::Stopped => filled(base).opacity(0.55).into_any_element(),
        DotKind::Ok | DotKind::Idle | DotKind::Err => filled(base).into_any_element(),
    }
}

/// The status dot's diameter.
const STATUS_DOT_SIZE: f32 = 8.0;

/// The pending dot: an svg whose alpha goes dim, bright and dim again once
/// each period.
fn pulsing_dot(color: gpui::Rgba) -> gpui::Svg {
    let dim = gpui::Transformation::alpha(0.35);
    let pulse = gpui::TimedTransformation::new(Duration::from_millis(1400))
        .from(dim)
        .to(gpui::Transformation::alpha(1.0))
        .with_easing(gpui::Easing::EaseInOut)
        .alternate()
        .with_max_fps(status_glyph::REPEATING_MAX_FPS);
    gpui::svg()
        .path(assets::STATUS_DISC_ICON)
        .flex_none()
        .size(px(STATUS_DOT_SIZE))
        .text_color(color)
        .with_timed_transformation(pulse)
}

/// The footer dot's colour, from the Tauri app's status tokens.
fn dot_color(dot: DotKind, t: &UiTheme) -> u32 {
    match dot {
        DotKind::Ok => t.status_ok,
        DotKind::Pending => t.warning,
        DotKind::Idle | DotKind::Stopped => t.status_idle,
        DotKind::Err => t.status_err,
    }
}

/// A flyout detail row: a muted label, the value on the right.
fn detail_row(label: &'static str, value: impl IntoElement, t: &UiTheme) -> Div {
    div()
        .flex()
        .justify_between()
        .items_center()
        .gap(px(12.0))
        .child(div().text_color(gpui::rgb(t.muted)).child(label))
        .child(value)
}

/// A clickable text button; a disabled one is dimmed and takes no clicks.
fn action_button(
    id: &'static str,
    label: &'static str,
    color: u32,
    enabled: bool,
    t: &UiTheme,
) -> Stateful<Div> {
    div()
        .id(id)
        .driver_id(move || id.to_owned())
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .text_color(gpui::rgb(color))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
        })
        .when(!enabled, |button| button.opacity(0.5))
        .child(tagged_text(id, label))
}

/// `text` in a box a spec finds by `<selector>=<text>`, so it reads what the
/// element shows rather than what the model would say.
fn tagged_text(selector: impl Into<String>, text: impl Into<SharedString>) -> Div {
    let text = text.into();
    let mut tag = selector.into();
    tag.push('=');
    tag.push_str(&text);
    div().driver_id(move || tag).child(text)
}

/// A button that opens `path` with the system's default application.
fn open_button(id: &'static str, label: &'static str, path: &Path, t: &UiTheme) -> Stateful<Div> {
    let path: PathBuf = path.to_path_buf();
    action_button(id, label, t.text, true, t).on_click(move |_, _, cx| cx.open_with_system(&path))
}

/// A plain text tooltip.
struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        tip_box(self.0.clone(), cx).driver_id(|| format!("tooltip={}", self.0))
    }
}

/// The box a plain text tooltip draws `text` in: a [`Tip`]'s, and a pane
/// header tip's.
pub(crate) fn tip_box(text: SharedString, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .px(px(6.0))
        .py(px(2.0))
        .font_family(fonts::ui_family(cx))
        .font_weight(fonts::ui_weight(cx, gpui::FontWeight::NORMAL))
        .bg(gpui::rgb(t.popover))
        .border_1()
        .border_color(gpui::rgb(t.popover_edge))
        .rounded(px(10.0))
        .text_size(ui_px(cx, UI_TEXT_SIZE))
        .text_color(gpui::rgb(t.text))
        .child(text)
}

/// The key a DIR or SH folder's scan answer is stored under: its normalized
/// path, case-folded where the file system folds case.
fn scan_key(path: &str) -> String {
    let key = normalize_fs_path(path);
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    }
}

fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// The widest a description tooltip draws, in logical px. Only the
/// Dashboard's ask buttons show one; a toast draws its descriptions inline,
/// as its window would cut a tooltip.
const DESCRIPTION_TIP_WIDTH: f32 = 420.0;

/// A tooltip of a sentence or more, wrapping within
/// [`DESCRIPTION_TIP_WIDTH`]: an answer's description.
struct DescriptionTip(SharedString);

impl Render for DescriptionTip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        tip_box(self.0.clone(), cx)
            .max_w(px(DESCRIPTION_TIP_WIDTH))
            .whitespace_normal()
            .driver_id(|| format!("tooltip={}", self.0))
    }
}

/// A wrapping tooltip reading `text`; see [`DescriptionTip`].
pub(crate) fn description_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| DescriptionTip(text.clone())).into()
}
