//! Follow tabs: asking This PC's daemon for one, activating the tab it
//! names, keeping each tab's follow of its file through the session's host
//! daemon while the tab is in the layout, and the tab's body: a header
//! naming the file and the file's lines as the follow sends them. A gate
//! log tab follows the log of a gate run its host's daemon published, by
//! the run's pid and slot start, and its header carries the tab's name, the
//! slot the run held, a chip with how it stands, the log's path, the host
//! when that is not This PC, Follow while the tab is scrolled up, and
//! buttons that copy the path and, on This PC, open it in the default app; a failed run gets a banner under it, and a log not
//! shown from its start a note over its lines.

use std::collections::HashSet;

use crate::RootView;
use crate::buttons::{ButtonSize, Layer, outlined_button};
use crate::chat_tail::{self, Tail, TailShows};
use crate::chat_view::file_name;
use crate::connection::Connection;
use crate::driver_id::DriverId as _;
use crate::fonts::{self, DEFAULT_FAMILY, ui_px_at};
use crate::gates::{self, GateTabStatus, RunKey, RunResult};
use crate::grid_view::muted_note;
use crate::notices::ToastKind;
use crate::tabs::host_of_wire;
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};
use crate::{UI_TEXT_SIZE, new_request_id};
use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, ScrollEvent, SharedString, Stateful, Window,
    div, prelude::*, px,
};
use protocol::error_codes::{LOG_OVERWRITTEN, NOT_FOUND};
use protocol::{
    ClientMessage, DaemonMessage, FEATURE_FILE_TAIL, FEATURE_GATE_LOG_TAIL, FollowSource,
    GateState, TabContent, TabEntry,
};

/// What a follow tab of a source this build does not know says.
const NEWER_APP: &str = "This tab needs a newer app.";

/// What a follow tab says when its host's daemon cannot follow files.
pub const CANNOT_FOLLOW: &str = "This host can't follow files.";

/// What a gate log tab says when the daemon of its host, named `host`,
/// cannot follow gate logs.
fn gate_cannot_follow(host: &str) -> String {
    format!("{host}'s daemon does not follow gate logs")
}

/// What a gate log tab says before its log sent any data.
pub const GATE_WAITING: &str = "Waiting for the gate's log\u{2026}";

/// What a gate log tab says when the daemon of its host, named `host`,
/// refuses its run as not found.
fn gate_run_gone(host: &str) -> String {
    format!("{host}'s daemon no longer knows this gate run, so its log cannot be followed.")
}

/// What a gate log tab says in place of lines once a later run has written
/// over its run's log.
pub const GATE_LOG_OVERWRITTEN: &str = "A later run has overwritten this log.";

/// The muted first line of a gate log tab whose log is not shown from its
/// start.
pub const GATE_CUT_NOTE: &str = "Earlier lines are not shown";

/// What a follow tab says once its host no longer lists its session.
pub const SESSION_ENDED: &str = "The session has ended.";

/// The toast an `OpenFollowTab` the daemon refused raises.
pub const OPEN_FAILED_TITLE: &str = "Couldn't open the follow tab";

/// A follow tab's line height, as a multiple of its text size.
const LINE_RATIO: f32 = 1.4;

/// A follow tab's padding, in pixels, across and down.
const PAD_X: f32 = 12.0;
const PAD_Y: f32 = 6.0;

/// What a follow tab follows: a session's file, or a gate run's log.
#[derive(Debug, Clone, Copy)]
enum FollowedSource<'a> {
    File { session_id: &'a str, path: &'a str },
    GateLog { pid: u32, started: DateTime<Utc> },
}

impl FollowedSource<'_> {
    /// The source as the wire names it.
    fn to_wire(self) -> FollowSource {
        match self {
            Self::File { session_id, path } => FollowSource::File {
                session_id: session_id.to_owned(),
                path: path.to_owned(),
            },
            Self::GateLog { pid, started } => FollowSource::GateLog { pid, started },
        }
    }
}

/// The follow `source` names; none for a source this build does not know.
fn followed_source(source: &FollowSource) -> Option<FollowedSource<'_>> {
    match source {
        FollowSource::File { session_id, path } => Some(FollowedSource::File { session_id, path }),
        FollowSource::GateLog { pid, started } => Some(FollowedSource::GateLog {
            pid: *pid,
            started: *started,
        }),
        FollowSource::Unknown => None,
    }
}

/// What a follow tab follows: the tab, the host it follows through and its
/// source.
struct Followed<'a> {
    tab_id: &'a str,
    host: HostKey,
    source: FollowedSource<'a>,
}

impl Followed<'_> {
    /// The key its follow is held under: the session id of a file, the
    /// [`chat_tail::gate_key`] of a gate log.
    fn session_key(&self) -> String {
        match self.source {
            FollowedSource::File { session_id, .. } => session_id.to_owned(),
            FollowedSource::GateLog { pid, started } => chat_tail::gate_key(pid, started),
        }
    }
}

/// What follow tab `tab` follows; none for another kind of tab or a
/// source this build does not know.
fn followed(tab: &TabEntry) -> Option<Followed<'_>> {
    let TabContent::Follow { source, host } = &tab.content else {
        return None;
    };
    let source = followed_source(source)?;
    Some(Followed {
        tab_id: &tab.id,
        host: host_of_wire(host.as_deref()),
        source,
    })
}

/// The log of the claim with gate `pid` and slot start `started` in
/// `state`, while it holds that claim and the claim names a log.
fn claim_log(state: Option<&GateState>, pid: u32, started: DateTime<Utc>) -> Option<String> {
    gates::every_slot(state?)
        .filter_map(|slot| slot.claim.as_ref())
        .find(|claim| claim.pid == Some(pid) && claim.started == Some(started))
        .and_then(|claim| claim.log.clone())
}

/// A held time of the seconds between `since` and `now`.
fn elapsed_text(since: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = i32::try_from((now - since).num_seconds()).unwrap_or(i32::MAX);
    gates::held_text(Some(f64::from(seconds)))
}

/// `word`, then ` · ` and the held time when it is known.
fn with_held(word: &str, held_seconds: Option<f64>) -> String {
    let held = gates::held_text(held_seconds);
    if held.is_empty() {
        word.to_owned()
    } else {
        format!("{word} \u{b7} {held}")
    }
}

/// What a gate log tab's state chip says at `now`; none for a run
/// neither the gate state, the claim memory nor the history knows.
fn chip_text(status: GateTabStatus, now: DateTime<Utc>) -> Option<String> {
    let (result, held_seconds) = match status {
        GateTabStatus::Running { since } => {
            return Some(format!("Running \u{b7} {}", elapsed_text(since, now)));
        }
        GateTabStatus::Queued => return Some("Queued".to_owned()),
        GateTabStatus::Unknown => return None,
        GateTabStatus::Ended {
            result,
            held_seconds,
            ..
        } => (result, held_seconds),
    };
    Some(match result {
        Some(RunResult::Ok) => with_held("Passed", held_seconds),
        Some(RunResult::Failed) => with_held("Failed", held_seconds),
        Some(RunResult::TimedOut) => with_held("Timed out", held_seconds),
        Some(RunResult::Abandoned) => "Abandoned".to_owned(),
        _ => "Ended".to_owned(),
    })
}

/// The colour of a gate log tab's state chip: the accent while running,
/// the queue rows' ochre while queued, the Gates panel's ok glyph colour for
/// a pass, danger for a bad end, muted otherwise.
fn chip_color(status: GateTabStatus, t: &UiTheme) -> u32 {
    match status {
        GateTabStatus::Running { .. } => t.accent,
        GateTabStatus::Queued => t.ochre,
        GateTabStatus::Ended {
            result: Some(RunResult::Ok),
            ..
        } => t.waiting,
        GateTabStatus::Ended {
            result: Some(result),
            ..
        } if result.bad() => t.danger,
        _ => t.muted,
    }
}

/// The banner under a failed, timed out or abandoned run's header.
fn banner_text(status: GateTabStatus) -> Option<String> {
    let GateTabStatus::Ended {
        result: Some(result),
        status,
        ..
    } = status
    else {
        return None;
    };
    match (result, status) {
        (RunResult::Failed, Some(code)) => Some(format!("The gate failed with exit {code}.")),
        (RunResult::Failed, None) => Some("The gate failed.".to_owned()),
        (RunResult::TimedOut, _) => Some("The gate timed out.".to_owned()),
        (RunResult::Abandoned, _) => Some("The gate was abandoned.".to_owned()),
        _ => None,
    }
}

/// A gate log tab's state chip (tagged `follow-tab-state-<id>`).
fn status_chip(
    tab_id: &str,
    status: GateTabStatus,
    now: DateTime<Utc>,
    t: &UiTheme,
) -> Option<Div> {
    let text = chip_text(status, now)?;
    let name = format!("follow-tab-state-{tab_id}");
    Some(
        div()
            .driver_id(move || name)
            .flex_none()
            .whitespace_nowrap()
            .text_color(gpui::rgb(chip_color(status, t)))
            .child(text),
    )
}

/// A failed run's banner (tagged `follow-tab-banner-<id>`): one line
/// washed and barred in the danger colour, as the Gates panel's bad rows.
fn status_banner(tab_id: &str, status: GateTabStatus, offset: i8, t: &UiTheme) -> Option<Div> {
    let text = banner_text(status)?;
    let name = format!("follow-tab-banner-{tab_id}");
    Some(
        div()
            .driver_id(move || name)
            .relative()
            .flex_none()
            .px(px(PAD_X))
            .py(px(4.0))
            .whitespace_nowrap()
            .overflow_hidden()
            .text_size(ui_px_at(offset, UI_TEXT_SIZE))
            .text_color(gpui::rgb(t.danger_text))
            .bg(gpui::rgba(t.danger_wash))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(gpui::rgb(t.danger)),
            )
            .child(text),
    )
}

/// The muted note over a gate log's lines (tagged `follow-tab-cut-<id>`)
/// when earlier lines are not shown.
fn cut_note(tab_id: &str, t: &UiTheme) -> Div {
    let name = format!("follow-tab-cut-{tab_id}");
    div()
        .driver_id(move || name)
        .text_color(gpui::rgb(t.muted))
        .child(GATE_CUT_NOTE)
}

/// A gate log tab's header buttons.
#[derive(Debug, Clone, Copy)]
enum GateHeaderAction {
    CopyPath,
    OpenDefault,
}

impl GateHeaderAction {
    fn label(self) -> &'static str {
        match self {
            Self::CopyPath => "Copy path",
            Self::OpenDefault => "Open in default app",
        }
    }

    fn selector(self, tab_id: &str) -> String {
        match self {
            Self::CopyPath => format!("follow-tab-copy-path-{tab_id}"),
            Self::OpenDefault => format!("follow-tab-open-{tab_id}"),
        }
    }
}

/// Where a follow tab's host stands: whether its connection is open,
/// whether its daemon follows files, and whether it lists the session.
#[derive(Debug, Clone, Copy)]
struct HostState {
    open: bool,
    can_tail: bool,
    listed: bool,
}

impl HostState {
    /// Whether the tab may ask the host to follow its file now.
    fn ready(self) -> bool {
        self.open && self.can_tail && self.listed
    }
}

/// What a follow tab's body shows.
#[derive(Debug, PartialEq, Eq)]
enum FollowBody<'a> {
    /// The host's daemon does not follow files.
    CannotFollow,
    /// The host no longer lists the session.
    Ended,
    /// No data yet.
    Waiting,
    /// The daemon's refusal.
    Refused(&'a str),
    /// The daemon no longer knows the gate run.
    RunGone,
    /// A later run has overwritten the gate run's log.
    Overwritten,
    /// The file's lines, oldest first.
    Lines(Vec<&'a str>),
}

/// What a follow tab shows, from where its host stands and the follow it
/// reads.
fn follow_body(state: HostState, tail: Option<&Tail>) -> FollowBody<'_> {
    if state.open && !state.can_tail {
        return FollowBody::CannotFollow;
    }
    if state.open && !state.listed {
        return FollowBody::Ended;
    }
    match tail.map(Tail::shows) {
        None | Some(TailShows::Nothing) => FollowBody::Waiting,
        Some(TailShows::Error(message)) => FollowBody::Refused(message),
        Some(TailShows::Lines(lines)) => FollowBody::Lines(lines),
    }
}

/// The text a body shows in place of lines, for what `source` names on the
/// host named `host`; none while it shows lines.
fn body_note(body: &FollowBody<'_>, source: FollowedSource<'_>, host: &str) -> Option<String> {
    match (body, source) {
        (FollowBody::CannotFollow, FollowedSource::File { .. }) => Some(CANNOT_FOLLOW.to_owned()),
        (FollowBody::CannotFollow, FollowedSource::GateLog { .. }) => {
            Some(gate_cannot_follow(host))
        }
        (FollowBody::Ended, _) => Some(SESSION_ENDED.to_owned()),
        (FollowBody::Waiting, FollowedSource::File { path, .. }) => {
            Some(format!("Waiting for {}\u{2026}", file_name(path)))
        }
        (FollowBody::Waiting, FollowedSource::GateLog { .. }) => Some(GATE_WAITING.to_owned()),
        (FollowBody::Refused(message), _) => Some((*message).to_owned()),
        (FollowBody::RunGone, _) => Some(gate_run_gone(host)),
        (FollowBody::Overwritten, _) => Some(GATE_LOG_OVERWRITTEN.to_owned()),
        (FollowBody::Lines(_), _) => None,
    }
}

/// A gate log tab's header button `action` (tagged as
/// [`GateHeaderAction::selector`] names it), styled as a viewer tab's header
/// buttons; disabled while the run's `log` is not known.
fn gate_header_button(
    tab_id: &str,
    action: GateHeaderAction,
    log: Option<String>,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let button = outlined_button(
        fonts::ui_text_size(cx),
        fonts::ui_weight_shift(cx),
        &action.selector(tab_id),
        ButtonSize::Compact,
        log.is_some(),
        Layer::Base,
        &theme(cx),
    )
    .flex_none()
    .child(action.label());
    let Some(log) = log else {
        return button;
    };
    button.on_click(
        cx.listener(move |this, _: &ClickEvent, window, cx| match action {
            GateHeaderAction::CopyPath => this.copy_to_clipboard(&log, cx),
            GateHeaderAction::OpenDefault => this.open_gate_log(Some(log.clone()), window, cx),
        }),
    )
}

impl RootView {
    /// Asks This PC's daemon to open, or focus, a follow tab of `path` in
    /// session `session_id` of `host`. The layout stays here, so the request
    /// goes here; it names the host the session is on, whose daemon the
    /// follow reads the file through. The path is sent as given: the
    /// session's daemon resolves it.
    pub fn open_follow_tab(&mut self, host: &HostKey, session_id: &str, path: &str) {
        let id = self.follow_opens.open_id();
        self.send_to(
            &HostKey::Local,
            ClientMessage::OpenFollowTab {
                id,
                source: FollowSource::File {
                    session_id: session_id.to_owned(),
                    path: path.to_owned(),
                },
                host: host.wire().map(str::to_owned),
                name: None,
            },
        );
    }

    /// The text `tab_id`'s body shows in place of its file's lines (a
    /// note, or the daemon's refusal), when it is a follow tab showing
    /// one.
    #[must_use]
    pub fn follow_tab_note(&self, tab_id: &str) -> Option<String> {
        let tab = self.tabs.tab(tab_id)?;
        let Some(followed) = followed(tab) else {
            return matches!(tab.content, TabContent::Follow { .. }).then(|| NEWER_APP.to_owned());
        };
        body_note(
            &self.follow_body_of(&followed),
            followed.source,
            &self.host_name(&followed.host),
        )
    }

    /// The lines follow tab `tab_id` draws; none while it shows a note.
    #[must_use]
    pub fn follow_tab_lines(&self, tab_id: &str) -> Option<Vec<String>> {
        let followed = followed(self.tabs.tab(tab_id)?)?;
        match self.follow_body_of(&followed) {
            FollowBody::Lines(lines) => Some(lines.into_iter().map(str::to_owned).collect()),
            _ => None,
        }
    }

    /// Whether follow tab `tab_id` follows its file's bottom; none while
    /// it reads no follow.
    #[must_use]
    pub fn follow_tab_following(&self, tab_id: &str) -> Option<bool> {
        self.chat
            .tails
            .tab(tab_id)
            .map(|tail| tail.tab_following(tab_id))
    }

    /// Every follow tab in the layout, with the file it follows.
    fn follow_tabs(&self) -> Vec<Followed<'_>> {
        self.tabs.tabs().iter().filter_map(followed).collect()
    }

    /// Where `followed`'s host stands for its follow: for a file, whether
    /// the connection is open, follows files and lists the session; for a
    /// gate log, whether the connection is open, follows gate logs and has
    /// pushed its gate state since it connected, the daemon having
    /// remembered the runs' logs by then.
    fn follow_host_state(&self, followed: &Followed<'_>) -> HostState {
        let conn = self.conn_of(&followed.host);
        let open = conn.is_some_and(Connection::is_open);
        match followed.source {
            FollowedSource::File { session_id, .. } => HostState {
                open,
                can_tail: conn.is_some_and(|conn| conn.supports(FEATURE_FILE_TAIL)),
                listed: self
                    .sidebar
                    .session_on(&followed.host, session_id)
                    .is_some(),
            },
            FollowedSource::GateLog { .. } => HostState {
                open,
                can_tail: conn.is_some_and(|conn| conn.supports(FEATURE_GATE_LOG_TAIL)),
                listed: self.gates_ui.state(&followed.host).is_some(),
            },
        }
    }

    /// Whether `followed` is a gate log a later run has overwritten, as its
    /// host's history says.
    fn log_overwritten(&self, followed: &Followed<'_>) -> bool {
        let FollowedSource::GateLog { pid, started } = followed.source else {
            return false;
        };
        self.gate_history_run(&followed.host, (pid, started))
            .is_some_and(|row| row.run.log_overwritten)
    }

    fn follow_body_of(&self, followed: &Followed<'_>) -> FollowBody<'_> {
        if self.log_overwritten(followed) {
            return FollowBody::Overwritten;
        }
        let mut state = self.follow_host_state(followed);
        // A gate log never ends with a session: until its host's gate state
        // arrives it waits.
        let gate = matches!(followed.source, FollowedSource::GateLog { .. });
        if gate {
            state.listed = true;
        }
        let tail = self.chat.tails.tab(followed.tab_id);
        let body = follow_body(state, tail);
        if !gate || !matches!(body, FollowBody::Refused(_)) {
            return body;
        }
        // These refusals of a gate log say so in words of the client's own.
        match tail.and_then(Tail::error_code) {
            Some(NOT_FOUND) => FollowBody::RunGone,
            Some(LOG_OVERWRITTEN) => FollowBody::Overwritten,
            _ => body,
        }
    }

    /// The gate run gate log tab `tab_id` follows, with its host.
    fn gate_run_of(&self, tab_id: &str) -> Option<(HostKey, RunKey)> {
        let tab = followed(self.tabs.tab(tab_id)?)?;
        match tab.source {
            FollowedSource::GateLog { pid, started } => Some((tab.host, (pid, started))),
            FollowedSource::File { .. } => None,
        }
    }

    /// How the run gate log tab `tab_id` follows stands; none for another
    /// tab.
    fn gate_status_of(&self, tab_id: &str) -> Option<GateTabStatus> {
        let (host, key) = self.gate_run_of(tab_id)?;
        Some(self.gate_tab_status(&host, key))
    }

    /// Every gate log tab in the layout, with the host and the run it
    /// follows.
    pub(crate) fn gate_log_tabs(&self) -> Vec<(&str, HostKey, RunKey)> {
        self.follow_tabs()
            .into_iter()
            .filter_map(|tab| match tab.source {
                FollowedSource::GateLog { pid, started } => {
                    Some((tab.tab_id, tab.host, (pid, started)))
                }
                FollowedSource::File { .. } => None,
            })
            .collect()
    }

    /// What gate log tab `tab_id`'s state chip says; none for another tab
    /// or a run nothing knows.
    #[must_use]
    pub fn follow_tab_chip(&self, tab_id: &str) -> Option<String> {
        chip_text(self.gate_status_of(tab_id)?, self.wall_now())
    }

    /// The slot gate log tab `tab_id`'s run held, as its header names it.
    #[must_use]
    pub fn follow_tab_slot(&self, tab_id: &str) -> Option<String> {
        let (host, key) = self.gate_run_of(tab_id)?;
        self.gate_run_slot(&host, key)
    }

    /// The banner under gate log tab `tab_id`'s header, for a failed,
    /// timed out or abandoned run.
    #[must_use]
    pub fn follow_tab_banner(&self, tab_id: &str) -> Option<String> {
        banner_text(self.gate_status_of(tab_id)?)
    }

    /// The log of gate run `key` of `host`, a path on that host: the
    /// remembered claim's, else the live one's, else the history's.
    fn gate_run_log(&self, host: &HostKey, key: RunKey) -> Option<String> {
        self.gate_claim_seen(host, key)
            .and_then(|seen| seen.claim.log.clone())
            .or_else(|| claim_log(self.gates_ui.state(host), key.0, key.1))
            .or_else(|| self.gate_history_run(host, key)?.run.log.clone())
    }

    /// The host and session of every follow tab that may ask for its file
    /// now: its host connected, following files and listing the session;
    /// a gate log tab's is its [`chat_tail::gate_key`], while its host
    /// follows gate logs.
    pub(crate) fn follow_tab_sessions_ready(&self) -> HashSet<(HostKey, String)> {
        self.follow_tabs()
            .into_iter()
            .filter(|tab| self.follow_host_state(tab).ready())
            .map(|tab| {
                let key = tab.session_key();
                (tab.host, key)
            })
            .collect()
    }

    /// Keeps each follow tab's follow while the tab is in the layout: a tab
    /// that left it stops reading (the follow's last reader sends the
    /// `UntailFile`), and a tab whose host is ready and which reads nothing
    /// yet starts (the follow's first reader sends the `TailFile` to the
    /// session's host). A tab whose host does not follow files, or no
    /// longer lists its session, asks for nothing. A gate log tab whose log
    /// was overwritten stops reading and does not start again. The history
    /// rows kept for closed gate log tabs go.
    pub(crate) fn sync_follow_tabs(&mut self) {
        self.prune_kept_gate_runs();
        let in_layout: HashSet<String> = self
            .follow_tabs()
            .into_iter()
            .map(|tab| tab.tab_id.to_owned())
            .collect();
        let wanted: Vec<(String, HostKey, FollowSource, bool)> = self
            .follow_tabs()
            .into_iter()
            .filter(|tab| !self.log_overwritten(tab))
            .map(|tab| {
                let ready = self.follow_host_state(&tab).ready();
                (tab.tab_id.to_owned(), tab.host, tab.source.to_wire(), ready)
            })
            .collect();
        let reading: HashSet<&str> = wanted.iter().map(|(tab_id, ..)| tab_id.as_str()).collect();
        let untails = self
            .chat
            .tails
            .tab_ids()
            .into_iter()
            .filter(|tab_id| !reading.contains(tab_id.as_str()))
            .filter_map(|tab_id| self.chat.tails.close_tab(&tab_id))
            .collect();
        self.send_untails(untails);
        self.follow_scrolls
            .retain(|tab_id, _| in_layout.contains(tab_id));
        for (tab_id, host, source, ready) in &wanted {
            self.follow_scrolls.entry(tab_id.clone()).or_default();
            if !ready || self.chat.tails.tab(tab_id).is_some() {
                continue;
            }
            self.open_tab_follow(tab_id, host, source);
        }
    }

    /// Follow tab `tab_id` starts reading `source` through `host`: the
    /// follow's first reader sends its `TailFile`, or a gate log's
    /// `TailGateLog`.
    fn open_tab_follow(&mut self, tab_id: &str, host: &HostKey, source: &FollowSource) {
        let request_id = new_request_id();
        let tails = &mut self.chat.tails;
        let ask = match source {
            FollowSource::File { session_id, path } => {
                tails.open_tab(host.clone(), session_id, path, tab_id, request_id)
            }
            FollowSource::GateLog { pid, started } => {
                tails.open_gate_tab(host.clone(), *pid, *started, tab_id, request_id)
            }
            FollowSource::Unknown => None,
        };
        if let Some(ask) = ask {
            self.send_to(host, ask);
        }
    }

    /// A follow tab's body (tagged `follow-tab-<id>`): a header naming the
    /// file, its full path and its host when that is not This PC; under it
    /// the file's lines, a note while there are none, or the daemon's
    /// refusal in the danger colour.
    pub(crate) fn follow_tab_element(
        &self,
        tab_id: &str,
        source: &FollowSource,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let offset = fonts::ui_text_size(cx);
        let selector = format!("follow-tab-{tab_id}");
        let Some(source) = followed_source(source) else {
            return muted_note(offset, NEWER_APP, &t)
                .driver_id(move || selector)
                .into_any_element();
        };
        let host = self
            .tabs
            .tab(tab_id)
            .and_then(followed)
            .map_or(HostKey::Local, |tab| tab.host);
        let followed = Followed {
            tab_id,
            host,
            source,
        };
        let content = self.follow_content(&followed, cx);
        let header = match source {
            FollowedSource::File { path, .. } => self.follow_header(&followed, path, offset, &t),
            FollowedSource::GateLog { pid, started } => {
                self.gate_log_header(&followed, (pid, started), cx)
            }
        };
        div()
            .driver_id(move || selector)
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(content)
            .into_any_element()
    }

    /// A follow tab's body under its header: its lines (a gate log's under
    /// the cut note when earlier lines are not shown), a note, or the
    /// daemon's refusal in the danger colour.
    fn follow_content(&self, followed: &Followed<'_>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let offset = fonts::ui_text_size(cx);
        let tab_id = followed.tab_id;
        let body = self.follow_body_of(followed);
        let note = body_note(&body, followed.source, &self.host_name(&followed.host));
        match body {
            FollowBody::Lines(lines) => {
                let gate = matches!(followed.source, FollowedSource::GateLog { .. });
                let cut = gate && self.chat.tails.tab(tab_id).is_some_and(Tail::cut);
                self.follow_lines(tab_id, lines, cut, cx)
            }
            FollowBody::Refused(_) | FollowBody::RunGone | FollowBody::Overwritten => {
                let name = format!("follow-tab-refused-{tab_id}");
                div()
                    .driver_id(move || name)
                    .flex_1()
                    .px(px(PAD_X))
                    .py(px(PAD_Y))
                    .text_size(ui_px_at(offset, UI_TEXT_SIZE))
                    .text_color(gpui::rgb(t.danger))
                    .children(note)
                    .into_any_element()
            }
            _ => muted_note(offset, note.unwrap_or_default(), &t).into_any_element(),
        }
    }

    /// The frame of a follow tab's header row (tagged
    /// `follow-tab-header-<id>`).
    fn follow_header_row(tab_id: &str, offset: i8, t: &UiTheme) -> Div {
        let name = format!("follow-tab-header-{tab_id}");
        div()
            .driver_id(move || name)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(PAD_X))
            .py(px(PAD_Y))
            .border_b_1()
            .border_color(gpui::rgb(t.line_strong))
            .text_size(ui_px_at(offset, UI_TEXT_SIZE))
    }

    /// A gate log tab's header: a row with the tab's name, the slot the run
    /// held (muted), its state chip, the log's path (muted, ellipsized), its
    /// host's name when that is not This PC, Follow while the tab is scrolled
    /// up, and Copy path and Open in default app, which need the path; under
    /// it a failed run's banner. The slot and the path come from the client's
    /// claim memory, so they stay once the run ends, and for a run it never saw
    /// busy from the history. A remote host's path is no path here, so its tab
    /// has no Open in default app.
    fn gate_log_header(&self, followed: &Followed<'_>, key: RunKey, cx: &mut Context<Self>) -> Div {
        let (tab_id, host) = (followed.tab_id, &followed.host);
        let t = theme(cx);
        let offset = fonts::ui_text_size(cx);
        let name = self.tabs.tab(tab_id).map_or_default(|tab| tab.name.clone());
        let slot = self.gate_run_slot(host, key);
        let log = self.gate_run_log(host, key);
        let status = self.gate_tab_status(host, key);
        let row = Self::follow_header_row(tab_id, offset, &t)
            .child(div().flex_none().text_color(gpui::rgb(t.text)).child(name))
            .children(slot.map(|slot| {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(gpui::rgb(t.muted))
                    .child(slot)
            }))
            .children(status_chip(tab_id, status, self.wall_now(), &t))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(gpui::rgb(t.muted))
                    .children(log.clone()),
            )
            .children(self.header_host(followed, &t))
            .children(self.follow_button(tab_id, cx))
            .child(gate_header_button(
                tab_id,
                GateHeaderAction::CopyPath,
                log.clone(),
                cx,
            ))
            .children(
                (*host == HostKey::Local)
                    .then(|| gate_header_button(tab_id, GateHeaderAction::OpenDefault, log, cx)),
            );
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(row)
            .children(status_banner(tab_id, status, offset, &t))
    }

    /// The Follow button (tagged `follow-tab-follow-<id>`), while follow
    /// tab `tab_id` reads a follow and is scrolled up from its bottom: a
    /// click follows the bottom again, which scrolls the lines there.
    fn follow_button(&self, tab_id: &str, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.follow_tab_following(tab_id) != Some(false) {
            return None;
        }
        let tab = tab_id.to_owned();
        let button = outlined_button(
            fonts::ui_text_size(cx),
            fonts::ui_weight_shift(cx),
            &format!("follow-tab-follow-{tab_id}"),
            ButtonSize::Compact,
            true,
            Layer::Base,
            &theme(cx),
        )
        .flex_none()
        .child("Follow")
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.chat.tails.resume_tab(&tab);
            cx.notify();
        }));
        Some(button)
    }

    /// A follow tab's header row: the file's name, its full path in the
    /// muted colour, and its host's name when that is not This PC.
    fn follow_header(&self, followed: &Followed<'_>, path: &str, offset: i8, t: &UiTheme) -> Div {
        Self::follow_header_row(followed.tab_id, offset, t)
            .child(
                div()
                    .flex_none()
                    .text_color(gpui::rgb(t.text))
                    .child(file_name(path).to_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(gpui::rgb(t.muted))
                    .child(path.to_owned()),
            )
            .children(self.header_host(followed, t))
    }

    /// The name of `followed`'s host in its header (tagged
    /// `follow-tab-host-<id>`); none for This PC.
    fn header_host(&self, followed: &Followed<'_>, t: &UiTheme) -> Option<Div> {
        if followed.host == HostKey::Local {
            return None;
        }
        let tag = format!("follow-tab-host-{}", followed.tab_id);
        Some(
            div()
                .driver_id(move || tag)
                .flex_none()
                .text_color(gpui::rgb(t.text_2))
                .child(self.host_name(&followed.host)),
        )
    }

    /// A follow tab's lines (tagged `follow-tab-lines-<id>`) in the
    /// terminal font, under the cut note when `cut`, scrolling, following the bottom while scrolled to it
    /// and holding still while scrolled up. The scrolling viewport is inset
    /// by [`PAD_Y`] so a line never paints under the header's border.
    fn follow_lines(
        &self,
        tab_id: &str,
        lines: Vec<&str>,
        cut: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let size = ui_px_at(fonts::ui_text_size(cx), UI_TEXT_SIZE);
        let line = (size / px(1.0) * LINE_RATIO).round();
        let family = self.sidebar.ui_state().terminal_font.family.as_deref();
        let name = format!("follow-tab-lines-{tab_id}");
        let column = div()
            .id(ElementId::Name(SharedString::from(name.clone())))
            .driver_id(move || name)
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px(px(PAD_X))
            .font_family(SharedString::from(
                family.unwrap_or(DEFAULT_FAMILY).to_owned(),
            ))
            .font_weight(fonts::mono_weight())
            .text_size(size)
            .line_height(px(line))
            .text_color(gpui::rgb(t.text_2))
            .children(cut.then(|| cut_note(tab_id, &t)))
            .children(lines.into_iter().enumerate().map(|(index, text)| {
                let line = div().child(text.to_owned());
                if index == 0 {
                    let name = format!("follow-tab-line-0-{tab_id}");
                    line.driver_id(move || name)
                } else {
                    line
                }
            }));
        let viewport = if let Some(handle) = self.follow_scrolls.get(tab_id).cloned() {
            if self.follow_tab_following(tab_id).unwrap_or(false) {
                handle.scroll_to_bottom();
            }
            let tab_id = tab_id.to_owned();
            column
                .track_scroll(&handle)
                .on_scroll(cx.listener(move |_, _: &ScrollEvent, _, cx| {
                    let (tab_id, handle) = (tab_id.clone(), handle.clone());
                    // Read once the wheel has moved the lines.
                    let root = cx.weak_entity();
                    cx.defer(move |cx| {
                        let scrolled = -handle.offset().y / px(1.0);
                        let max_scroll = handle.max_offset().y / px(1.0);
                        let read = root.update(cx, |this, cx| {
                            this.chat
                                .tails
                                .on_tab_scrolled(&tab_id, scrolled, max_scroll);
                            cx.notify();
                        });
                        if let Err(err) = read {
                            tracing::debug!("a follow tab scroll's root view has gone: {err:#}");
                        }
                    });
                }))
                .into_any_element()
        } else {
            column.into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .py(px(PAD_Y))
            .bg(gpui::rgb(t.sunken))
            .child(viewport)
            .into_any_element()
    }

    /// Folds a follow tab's open answer in; returns whether nothing else is
    /// owed it. A follow tab lives in This PC's layout, so only This PC's
    /// answer names one; the tab it names is activated now when it is
    /// listed, else once its `TabUpdated` lists it.
    pub(crate) fn on_follow_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if *host != HostKey::Local {
            return false;
        }
        match msg {
            DaemonMessage::Welcome { .. } => {
                self.follow_opens.reset();
                false
            }
            DaemonMessage::FollowTabOpened { id, tab_id } => {
                let known = self.tabs.tab(tab_id).is_some();
                if let Some(tab_id) = self.follow_opens.opened(id, tab_id, known, (self.now)()) {
                    // Re-opening the active tab focuses it again too.
                    self.last_active_tab = None;
                    self.tabs.activate(&tab_id);
                    self.after_tabs_change(window, cx);
                }
                true
            }
            DaemonMessage::Error {
                message,
                request_id: Some(id),
                ..
            } if self.follow_opens.failed(id) => {
                tracing::warn!("the daemon could not open a follow tab: {message}");
                self.push_toast(
                    ToastKind::Warning,
                    OPEN_FAILED_TITLE,
                    Some(message.clone()),
                    cx,
                );
                true
            }
            _ => false,
        }
    }

    /// Activates the tab an `OpenFollowTab` named before the tab list held
    /// it, once it does.
    pub(crate) fn activate_pending_follow_tab(&mut self) {
        let now = (self.now)();
        let tabs = &self.tabs;
        let ready = self
            .follow_opens
            .take_ready(|tab_id| tabs.tab(tab_id).is_some(), now);
        if let Some(tab_id) = ready {
            self.tabs.activate(&tab_id);
        }
    }
}
