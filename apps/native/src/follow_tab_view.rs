//! Follow tabs: asking This PC's daemon for one, activating the tab it
//! names, keeping each tab's follow of its file through the session's host
//! daemon while the tab is in the layout, and the tab's body: a header
//! naming the file and the file's lines as the follow sends them. A gate
//! log tab follows the log of a gate run its host's daemon published, by
//! the run's pid and slot start, under the header
//! [`crate::gate_log_view`] draws, with a note over the lines of a log not
//! shown from its start.

use std::collections::HashSet;

use crate::RootView;
use crate::buttons::{ButtonSize, Layer, outlined_button};
use crate::chat_tail::{self, Tail, TailShows};
use crate::chat_view::file_name;
use crate::connection::Connection;
use crate::driver_id::DriverId as _;
use crate::fonts::{self, DEFAULT_FAMILY, ui_px_at};
use crate::gate_log::GateLogView;
use crate::gate_log_view::{
    GATE_LOG_OVERWRITTEN, GATE_WAITING, cut_note, gate_cannot_follow, gate_run_gone,
};
use crate::grid_view::muted_note;
use crate::notices::ToastKind;
use crate::tabs::host_of_wire;
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};
use crate::{UI_TEXT_SIZE, new_request_id};
use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Pixels, ScrollEvent, SharedString,
    Stateful, Window, div, prelude::*, px,
};
use protocol::error_codes::{LOG_OVERWRITTEN, NOT_FOUND};
use protocol::{
    ClientMessage, DaemonMessage, FEATURE_FILE_TAIL, FEATURE_GATE_LOG_TAIL, FEATURE_GATE_LOG_VIEW,
    FollowSource, TabContent, TabEntry,
};

/// What a follow tab of a source this build does not know says.
const NEWER_APP: &str = "This tab needs a newer app.";

/// What a follow tab says when its host's daemon cannot follow files.
pub const CANNOT_FOLLOW: &str = "This host can't follow files.";

/// What a follow tab says once its host no longer lists its session.
pub const SESSION_ENDED: &str = "The session has ended.";

/// The toast an `OpenFollowTab` the daemon refused raises.
pub const OPEN_FAILED_TITLE: &str = "Couldn't open the follow tab";

/// A follow tab's line height, as a multiple of its text size.
const LINE_RATIO: f32 = 1.4;

/// A follow tab's padding, in pixels, across and down.
pub(crate) const PAD_X: f32 = 12.0;
pub(crate) const PAD_Y: f32 = 6.0;

/// A follow tab in the layout as the sync reads it.
struct WantedFollow {
    tab_id: String,
    host: HostKey,
    source: FollowSource,
    /// Whether its host may be asked now.
    ready: bool,
    /// Whether it reads a gate log's view, not a follow.
    viewed: bool,
}

/// What a follow tab follows: a session's file, or a gate run's log.
#[derive(Debug, Clone, Copy)]
pub(crate) enum FollowedSource<'a> {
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
pub(crate) struct Followed<'a> {
    pub(crate) tab_id: &'a str,
    pub(crate) host: HostKey,
    pub(crate) source: FollowedSource<'a>,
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
pub(crate) fn followed(tab: &TabEntry) -> Option<Followed<'_>> {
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
    /// The numbered lines and the outline of a gate log's view.
    Log,
}

/// What a gate log tab shows for its daemon's refusal: some say so in words
/// of the client's own.
fn refused_gate<'a>(code: Option<&str>, message: &'a str) -> FollowBody<'a> {
    match code {
        Some(NOT_FOUND) => FollowBody::RunGone,
        Some(LOG_OVERWRITTEN) => FollowBody::Overwritten,
        _ => FollowBody::Refused(message),
    }
}

/// What a gate log tab reading `view` shows.
fn view_body(view: &GateLogView) -> FollowBody<'_> {
    match view.refusal() {
        Some(refusal) => refused_gate(refusal.code.as_deref(), &refusal.message),
        None if view.heard() => FollowBody::Log,
        None => FollowBody::Waiting,
    }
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
        (FollowBody::Lines(_) | FollowBody::Log, _) => None,
    }
}

/// A follow tab's text size and its line height, in pixels.
pub(crate) fn line_size(cx: &App) -> (Pixels, f32) {
    let size = ui_px_at(fonts::ui_text_size(cx), UI_TEXT_SIZE);
    (size, (size / px(1.0) * LINE_RATIO).round())
}

impl RootView {
    /// The font family a follow tab's lines are drawn in: the terminals'.
    pub(crate) fn log_family(&self) -> SharedString {
        let family = self.sidebar.ui_state().terminal_font.family.clone();
        SharedString::from(family.unwrap_or_else(|| DEFAULT_FAMILY.to_owned()))
    }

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

    /// The lines follow tab `tab_id` draws, of a gate log's view the held ones
    /// in view; none while it shows a note.
    #[must_use]
    pub fn follow_tab_lines(&self, tab_id: &str) -> Option<Vec<String>> {
        let followed = followed(self.tabs.tab(tab_id)?)?;
        match self.follow_body_of(&followed) {
            FollowBody::Lines(lines) => Some(lines.into_iter().map(str::to_owned).collect()),
            FollowBody::Log => Some(self.gate_log_lines_in_view(tab_id)),
            _ => None,
        }
    }

    /// Whether follow tab `tab_id` follows its file's bottom; none while
    /// it reads no follow.
    #[must_use]
    pub fn follow_tab_following(&self, tab_id: &str) -> Option<bool> {
        self.gate_logs.tab_following(tab_id).or_else(|| {
            let tail = self.chat.tails.tab(tab_id)?;
            Some(tail.tab_following(tab_id))
        })
    }

    /// Every follow tab in the layout, with the file it follows.
    pub(crate) fn follow_tabs(&self) -> Vec<Followed<'_>> {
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
        if let Some(view) = self.gate_logs.tab(followed.tab_id)
            && (!state.open || state.can_tail)
        {
            return view_body(view);
        }
        let tail = self.chat.tails.tab(followed.tab_id);
        match follow_body(state, tail) {
            FollowBody::Refused(message) if gate => {
                refused_gate(tail.and_then(Tail::error_code), message)
            }
            body => body,
        }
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
    /// longer lists its session, asks for nothing. A gate log tab reads a view
    /// of the log in place of a follow where its host's daemon offers one, and
    /// changes over when that changes. A gate log tab whose log was
    /// overwritten stops reading and does not start again. The history
    /// rows kept for closed gate log tabs go.
    pub(crate) fn sync_follow_tabs(&mut self) {
        self.prune_kept_gate_runs();
        let in_layout: HashSet<String> = self
            .follow_tabs()
            .into_iter()
            .map(|tab| tab.tab_id.to_owned())
            .collect();
        let wanted: Vec<WantedFollow> = self
            .follow_tabs()
            .into_iter()
            .filter(|tab| !self.log_overwritten(tab))
            .map(|tab| WantedFollow {
                tab_id: tab.tab_id.to_owned(),
                source: tab.source.to_wire(),
                ready: self.follow_host_state(&tab).ready(),
                viewed: self.views_gate_log(&tab),
                host: tab.host,
            })
            .collect();
        self.stop_unwanted_follows(&wanted);
        self.follow_scrolls
            .retain(|tab_id, _| in_layout.contains(tab_id));
        self.gate_log_tabs_ui
            .retain(|tab_id, _| in_layout.contains(tab_id));
        for tab in wanted {
            self.follow_scrolls.entry(tab.tab_id.clone()).or_default();
            let reads = self.chat.tails.tab(&tab.tab_id).is_some()
                || self.gate_logs.tab(&tab.tab_id).is_some();
            if tab.ready && !reads {
                self.open_tab_follow(&tab);
            }
        }
    }

    /// Ends the follow or the view of every tab not among `wanted`, and of
    /// every one whose host is ready to send it the other.
    fn stop_unwanted_follows(&mut self, wanted: &[WantedFollow]) {
        let unwanted = |tab_id: &String, viewed: bool| {
            !wanted
                .iter()
                .any(|tab| tab.tab_id == *tab_id && (!tab.ready || tab.viewed == viewed))
        };
        let mut stops = Vec::new();
        for tab_id in self.chat.tails.tab_ids() {
            if unwanted(&tab_id, false) {
                stops.extend(self.chat.tails.close_tab(&tab_id));
            }
        }
        for tab_id in self.gate_logs.tab_ids() {
            if unwanted(&tab_id, true) {
                stops.extend(self.gate_logs.close_tab(&tab_id));
            }
        }
        self.send_untails(stops);
    }

    /// Whether `followed` is a gate log its host's daemon sends as a view.
    fn views_gate_log(&self, followed: &Followed<'_>) -> bool {
        matches!(followed.source, FollowedSource::GateLog { .. })
            && self
                .conn_of(&followed.host)
                .is_some_and(|conn| conn.supports(FEATURE_GATE_LOG_VIEW))
    }

    /// A follow tab starts reading what `tab` says through its host: the
    /// follow's first reader sends its `TailFile`, or a gate log's
    /// `ViewGateLog` or `TailGateLog`.
    fn open_tab_follow(&mut self, tab: &WantedFollow) {
        let request_id = new_request_id();
        let (tab_id, host) = (tab.tab_id.as_str(), tab.host.clone());
        let tails = &mut self.chat.tails;
        let ask = match &tab.source {
            FollowSource::File { session_id, path } => {
                tails.open_tab(host, session_id, path, tab_id, request_id)
            }
            FollowSource::GateLog { pid, started } if tab.viewed => {
                self.open_gate_log_view(tab_id, &host, (*pid, *started), request_id)
            }
            FollowSource::GateLog { pid, started } => {
                tails.open_gate_tab(host, *pid, *started, tab_id, request_id)
            }
            FollowSource::Unknown => None,
        };
        if let Some(ask) = ask {
            self.send_to(&tab.host, ask);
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
            FollowBody::Log => self.gate_log_body(tab_id, cx),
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
    pub(crate) fn follow_header_row(tab_id: &str, offset: i8, t: &UiTheme) -> Div {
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

    /// The Follow button (tagged `follow-tab-follow-<id>`), while follow
    /// tab `tab_id` reads a follow and is scrolled up from its bottom: a
    /// click follows the bottom again, which scrolls the lines there.
    pub(crate) fn follow_button(
        &self,
        tab_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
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
            if !this.gate_logs.resume(&tab) {
                this.chat.tails.resume_tab(&tab);
            }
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
    pub(crate) fn header_host(&self, followed: &Followed<'_>, t: &UiTheme) -> Option<Div> {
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
        let (size, line) = line_size(cx);
        let family = self.log_family();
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
            .font_family(family)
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
    /// listed, else once its `TabUpdated` lists it. Any host's `Welcome` has
    /// its gate log views wait to be asked for again.
    pub(crate) fn on_follow_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(msg, DaemonMessage::Welcome { .. }) {
            self.gate_logs.reset_host(host);
        }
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
