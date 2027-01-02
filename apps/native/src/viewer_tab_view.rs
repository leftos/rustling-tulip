//! Viewer tabs on the root view: opening one, building their state from the
//! tab list and reading their files, the daemon's answers, the keyboard,
//! and the body: a header with the file's name, its folder and the open and
//! copy buttons, over the file's numbered, coloured lines or the banner that
//! says why none show. The state is [`crate::viewer_tab`].

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, Focusable,
    FontWeight, HighlightStyle, Hsla, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollStrategy, SharedString, Stateful,
    StyledText, Subscription, UniformListScrollHandle, WeakEntity, Window, canvas, div, point,
    prelude::*, px, svg, uniform_list,
};
use protocol::{ClientMessage, DaemonMessage, TabContent};

use crate::assets::SIDEBAR_MORE_ICON;
use crate::buttons::{ButtonSize, Layer, outlined_button, primary_button};
use crate::diff_tab::split_path;
use crate::driver_id::DriverId as _;
use crate::fonts;
use crate::grid_view::text_width;
use crate::notices::ToastKind;
use crate::open::OpenJob;
use crate::open_view::{Origin, Route, Then};
use crate::path_box::{PathBoxIds, path_box};
use crate::remote_mode::LOCAL_FILES_REASON;
use crate::syntax::{self, Highlighted, TokenClass};
use crate::target::HostKey;
use crate::text_input::{TextChanged, TextInput, TextInputEvent};
use crate::ui_theme::{UiTheme, theme};
use crate::viewer_find::{self, Match, Segment, Tint};
use crate::viewer_header_fit::{self, ViewerHeaderFit};
use crate::viewer_md_view::markdown_toggle;
use crate::viewer_tab::{
    self, Activation, FindBar, MarkdownMode, OPEN_FAILED_TITLE, ReadFailure, ViewerOrigin,
    ViewerTab, ViewerTarget, ViewerText,
};
use crate::{RootView, UI_TEXT_SIZE, tooltip};

/// The header's height, the diff tab's: a fixed strip above the scrolling text.
const HEADER_HEIGHT: f32 = 42.0;
const HEADER_PAD_LEFT: f32 = viewer_header_fit::PAD_LEFT;
const HEADER_PAD_RIGHT: f32 = viewer_header_fit::PAD_RIGHT;
/// A compact button's side padding and border, in px, as `buttons` draws
/// it.
const COMPACT_BUTTON_PAD: f32 = 12.0;
const COMPACT_BUTTON_BORDER: f32 = 1.0;
/// The room between the Rendered and Source buttons, as `markdown_toggle`
/// draws it.
const TOGGLE_GAP: f32 = 4.0;
/// The ⋯ button's icon side, in px, and its tooltip.
const MORE_ICON_SIZE: f32 = 15.0;
const MORE_TIP: &str = "More actions";
/// The room between the header's bottom edge and its ⋯ menu, in px.
const MENU_BELOW_HEADER: f32 = 4.0;
/// The gutter's line numbers' size and the room right of them, the diff
/// view's.
const GUTTER_TEXT_SIZE: f32 = 11.0;
const GUTTER_PAD: f32 = 12.0;
/// A digit's width per pixel of text size: the guess where the gutter's font
/// gives no measured advance.
const DIGIT_WIDTH_RATIO: f32 = 0.6;
/// A line's height per pixel of the font size.
const LINE_HEIGHT_RATIO: f32 = 1.4;
/// The room between the text and the gutter, in px.
const TEXT_PAD_LEFT: f32 = 8.0;
/// The viewer tab the phone's viewer page reads its file under, which no
/// layout lists.
pub(crate) const PHONE_VIEWER_ID: &str = "phone-viewer";

/// The driver id of viewer tab `tab_id`'s body.
pub(crate) fn viewer_body_id(tab_id: &str) -> String {
    format!("viewer-{tab_id}")
}

/// The header's path box's selectors.
const PATH_IDS: PathBoxIds = PathBoxIds {
    root: "viewer-path",
    name: "viewer-path-name",
    folder: "viewer-path-folder",
};
/// A find match's tint: the accent, lighter than a selected row's
/// [`UiTheme::input_selection`], so a match on a selected row still shows.
pub(crate) fn find_match_bg(t: &UiTheme) -> u32 {
    (t.accent << 8) | 0x40
}
/// The tint of the match the find bar is on: the accent, stronger.
pub(crate) fn find_current_bg(t: &UiTheme) -> u32 {
    (t.accent << 8) | 0xa6
}
/// The find bar's height, its query field's width and the room its count
/// keeps, in px.
pub(crate) const FIND_BAR_HEIGHT: f32 = 38.0;
pub(crate) const FIND_FIELD_WIDTH: f32 = 260.0;
pub(crate) const FIND_COUNT_WIDTH: f32 = 64.0;
pub(crate) const FIND_PLACEHOLDER: &str = "Find";

/// A find bar button's action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindAction {
    Prev,
    Next,
    MatchCase,
}

impl FindAction {
    const ALL: [Self; 3] = [Self::Prev, Self::Next, Self::MatchCase];

    fn selector(self, tab_id: &str) -> String {
        let name = match self {
            Self::Prev => "prev",
            Self::Next => "next",
            Self::MatchCase => "case",
        };
        format!("viewer-find-{name}-{tab_id}")
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Prev => "Previous",
            Self::Next => "Next",
            Self::MatchCase => "Match case",
        }
    }

    pub(crate) fn tooltip(self) -> &'static str {
        match self {
            Self::Prev => "Previous match (Shift+Enter)",
            Self::Next => "Next match (Enter)",
            Self::MatchCase => "Match case",
        }
    }
}

/// A header button's action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderAction {
    OpenDefault,
    Reveal,
    CopyPath,
    CopyAll,
}

impl HeaderAction {
    pub(crate) const ALL: [Self; 4] = [
        Self::OpenDefault,
        Self::Reveal,
        Self::CopyPath,
        Self::CopyAll,
    ];

    pub(crate) fn selector(self, tab_id: &str) -> String {
        let name = match self {
            Self::OpenDefault => "open-default",
            Self::Reveal => "reveal",
            Self::CopyPath => "copy-path",
            Self::CopyAll => "copy-all",
        };
        format!("viewer-{name}-{tab_id}")
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::OpenDefault => "Open in default app",
            Self::Reveal => "Reveal",
            Self::CopyPath => "Copy path",
            Self::CopyAll => "Copy all",
        }
    }
}

/// What one frame of a viewer tab's line list draws from.
struct Rows {
    tab_id: String,
    text: Arc<ViewerText>,
    spans: Option<Arc<Highlighted>>,
    /// The row the line target names, drawn highlighted.
    target: Option<usize>,
    /// The rows selected, drawn tinted.
    selected: Option<Range<usize>>,
    /// The find matches, sorted by line, while the find bar shows.
    matches: Option<Arc<[Match]>>,
    /// The match the find bar is on.
    current: Option<Match>,
    line_height: f32,
    gutter_width: f32,
    colors: [Hsla; 6],
    /// The theme the rows draw in.
    theme: UiTheme,
    /// The root view, which a press on a row updates, and the viewer body's
    /// focus, which the press takes; `None` where a press selects nothing.
    press: Option<(WeakEntity<RootView>, FocusHandle)>,
}

impl Rows {
    /// Rows `range`: each a gutter with its line number, then its text.
    fn render(&self, range: Range<usize>) -> Vec<Div> {
        range
            .filter(|index| *index < self.text.line_count())
            .map(|index| self.row(index))
            .collect()
    }

    fn row(&self, index: usize) -> Div {
        let t = &self.theme;
        let number = index + 1;
        let selector = format!("viewer-line-{}-{number}", self.tab_id);
        let text_selector = format!("viewer-text-{}-{number}", self.tab_id);
        let selected = self
            .selected
            .as_ref()
            .is_some_and(|range| range.contains(&index));
        let line = self.text.line(index);
        let fits = |span: &Range<usize>| {
            span.end <= line.len()
                && line.is_char_boundary(span.start)
                && line.is_char_boundary(span.end)
        };
        let syntax: Vec<(Range<usize>, TokenClass)> = self
            .spans
            .as_ref()
            .and_then(|spans| spans.get(index))
            .map_or_default(|spans| {
                spans
                    .iter()
                    .filter(|(span, _)| fits(span))
                    .cloned()
                    .collect()
            });
        let found: Vec<Range<usize>> = self.matches.as_deref().map_or_default(|matches| {
            viewer_find::on_line(matches, index)
                .iter()
                .map(|found| found.range.clone())
                .filter(fits)
                .collect()
        });
        let current = self
            .current
            .as_ref()
            .filter(|found| found.line == index)
            .map(|found| found.range.clone())
            .filter(fits);
        let highlights: Vec<(Range<usize>, HighlightStyle)> =
            if found.is_empty() && current.is_none() {
                syntax
                    .into_iter()
                    .filter_map(|(range, class)| {
                        self.segment_style(&Segment {
                            range,
                            syntax: Some(class),
                            tint: Tint::None,
                        })
                    })
                    .collect()
            } else {
                viewer_find::merge_segments(line.len(), &syntax, &found, current.as_ref())
                    .iter()
                    .filter_map(|segment| self.segment_style(segment))
                    .collect()
            };
        // A hovered line lifts its quiet number to secondary text, which
        // keeps 4.5:1 on the hover fill.
        let hovered = self.target == Some(index) && !selected;
        div()
            .w_full()
            .h(px(self.line_height))
            .flex()
            .flex_row()
            .items_center()
            .when(hovered, |row| row.bg(gpui::rgb(t.hover_bg)))
            .when(selected, |row| row.bg(gpui::rgba(t.input_selection)))
            .when_some(self.on_press(index), |row, press| {
                row.on_mouse_down(MouseButton::Left, press)
            })
            .child(
                div()
                    .driver_id(move || selector)
                    .flex_none()
                    .w(px(self.gutter_width))
                    .pr(px(GUTTER_PAD))
                    .whitespace_nowrap()
                    .text_right()
                    .text_size(px(GUTTER_TEXT_SIZE))
                    .text_color(gpui::rgb(if hovered { t.muted } else { t.subtle }))
                    .child(number.to_string()),
            )
            .child(
                div()
                    .driver_id(move || text_selector)
                    .flex_1()
                    .min_w(px(0.0))
                    .pl(px(TEXT_PAD_LEFT))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(StyledText::new(line.to_owned()).with_highlights(highlights)),
            )
    }

    /// A left press on row `index`: the body takes the keyboard and the row
    /// is selected, or with Shift the run from the anchor to it. `None`
    /// where a press selects nothing.
    fn on_press(
        &self,
        index: usize,
    ) -> Option<impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static> {
        let (root, focus) = self.press.clone()?;
        let tab_id = self.tab_id.clone();
        Some(
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                focus.focus(window, cx);
                // Fails only when the view is gone, and the tab with it.
                root.update(cx, |root, cx| {
                    root.press_viewer_line(&tab_id, index, event.modifiers.shift, cx);
                })
                .ok();
            },
        )
    }

    /// How a segment of a line is drawn: its syntax colour and its find
    /// tint; `None` for a plain one.
    fn segment_style(
        &self,
        segment: &Segment<TokenClass>,
    ) -> Option<(Range<usize>, HighlightStyle)> {
        let background = match segment.tint {
            Tint::None => None,
            Tint::Match => Some(find_match_bg(&self.theme)),
            Tint::Current => Some(find_current_bg(&self.theme)),
        };
        if segment.syntax.is_none() && background.is_none() {
            return None;
        }
        let style = HighlightStyle {
            color: segment.syntax.map(|class| self.colors[class.index()]),
            background_color: background.map(|tint| Hsla::from(gpui::rgba(tint))),
            ..HighlightStyle::default()
        };
        Some((segment.range.clone(), style))
    }
}

impl RootView {
    /// Asks the daemon to open, or focus, a viewer tab of `path`, a file of
    /// this PC; the tab it names is activated and its target moves to
    /// `line`. The path is trimmed and made absolute first; an empty one
    /// sends nothing.
    pub fn open_viewer(&mut self, path: &str, line: Option<u32>) {
        self.open_viewer_at(path, line.map(ViewerTarget::Line));
    }

    /// [`RootView::open_viewer`] at `target`: a line, or the heading of a
    /// Markdown file.
    pub(crate) fn open_viewer_at(&mut self, path: &str, target: Option<ViewerTarget>) {
        let normalised = match viewer_tab::normalise_path(path) {
            Ok(normalised) => normalised,
            Err(err) => {
                tracing::warn!("no viewer tab opened for {path:?}: {err}");
                return;
            }
        };
        let id = self.viewer_opens.open_id(target);
        self.send_to(
            &HostKey::Local,
            ClientMessage::OpenViewerTab {
                id,
                path: normalised,
            },
        );
    }

    /// Gives every viewer tab its state, deriving where its file comes from,
    /// drops the state of tabs that are gone, and starts reading the file of
    /// every tab not read yet. The phone's reserved viewer tab, which no
    /// layout lists, is kept.
    pub fn reconcile_viewer_tabs(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<(String, String)> = self
            .tabs
            .tabs()
            .iter()
            .filter_map(|tab| match &tab.content {
                TabContent::Viewer { path } => Some((tab.id.clone(), path.clone())),
                TabContent::Grid { .. }
                | TabContent::Diff { .. }
                | TabContent::Follow { .. }
                | TabContent::Dashboard
                | TabContent::Costs
                | TabContent::Plan
                | TabContent::Unknown => None,
            })
            .collect();
        self.viewer_tabs.retain(|tab_id, _| {
            tab_id == PHONE_VIEWER_ID || paths.iter().any(|(id, _)| id == tab_id)
        });
        self.viewer_headers
            .retain(|tab_id, _| self.viewer_tabs.contains_key(tab_id));
        self.drop_stale_viewer_menu();
        let opens_local_files = self.capabilities().opens_local_files();
        let download_root = self.remote_files_root.as_ref().ok().map(PathBuf::as_path);
        let markdown_default = self.viewer_markdown_default();
        for (tab_id, path) in paths {
            self.viewer_tabs.entry(tab_id).or_insert_with(|| {
                let origin =
                    viewer_tab::derive_origin(Path::new(&path), download_root, opens_local_files);
                ViewerTab::new(path, origin, markdown_default)
            });
        }
        self.start_viewer_reads(cx);
    }

    /// How a Markdown file shows when its tab opens: rendered or as source,
    /// as the user last chose.
    fn viewer_markdown_default(&self) -> MarkdownMode {
        if self.sidebar.ui_state().viewer_markdown_rendered {
            MarkdownMode::Rendered
        } else {
            MarkdownMode::Source
        }
    }

    /// Opens the phone's viewer page's file at `path` under the reserved
    /// tab [`PHONE_VIEWER_ID`], replacing the file it held, and starts
    /// reading it.
    pub(crate) fn open_phone_viewer(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let opens_local_files = self.capabilities().opens_local_files();
        let download_root = self.remote_files_root.as_ref().ok().map(PathBuf::as_path);
        let origin = viewer_tab::derive_origin(&path, download_root, opens_local_files);
        let path = path
            .into_os_string()
            .into_string()
            .unwrap_or_else(|raw| raw.to_string_lossy().into_owned());
        let tab = ViewerTab::new(path, origin, self.viewer_markdown_default());
        self.viewer_tabs.insert(PHONE_VIEWER_ID.to_owned(), tab);
        self.start_viewer_reads(cx);
    }

    /// Drops the phone's reserved viewer tab and the file it held.
    pub(crate) fn close_phone_viewer(&mut self) {
        self.viewer_tabs.remove(PHONE_VIEWER_ID);
    }

    /// Starts reading the file of every viewer tab not read yet.
    fn start_viewer_reads(&mut self, cx: &mut Context<Self>) {
        let reads: Vec<(String, PathBuf, u64)> = self
            .viewer_tabs
            .iter_mut()
            .filter_map(|(tab_id, tab)| {
                let read = tab.begin_read()?;
                Some((tab_id.clone(), PathBuf::from(tab.path()), read))
            })
            .collect();
        for (tab_id, path, read) in reads {
            Self::read_viewer_file(tab_id, path, read, cx);
        }
    }

    /// Reads tab `tab_id`'s file at `path` on the background executor as
    /// its read `read`.
    fn read_viewer_file(tab_id: String, path: PathBuf, read: u64, cx: &mut Context<Self>) {
        let work = cx
            .background_executor()
            .spawn(async move { viewer_tab::read_file(&path) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            // Fails only when the view is gone, and the tab with it.
            this.update(cx, |root, cx| {
                root.finish_viewer_read(&tab_id, read, result, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The active tab became a viewer tab: its file is statted on the
    /// background executor and, when its modified time or size changed
    /// since the last read, read again in place.
    pub(crate) fn reload_active_viewer(&mut self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.tabs.active_id().map(str::to_owned) else {
            return;
        };
        let Some(tab) = self.viewer_tabs.get(&tab_id) else {
            return;
        };
        if !tab.can_reload() {
            return;
        }
        let path = PathBuf::from(tab.path());
        let stat_path = path.clone();
        let work = cx
            .background_executor()
            .spawn(async move { viewer_tab::file_stamp(&stat_path) });
        cx.spawn(async move |this, cx| {
            let now = work.await;
            // Fails only when the view is gone, and the tab with it.
            this.update(cx, |root, cx| {
                let read = root
                    .viewer_tabs
                    .get_mut(&tab_id)
                    .filter(|tab| tab.needs_reload(now))
                    .and_then(|tab| tab.begin_reload(now));
                if let Some(read) = read {
                    Self::read_viewer_file(tab_id, path, read, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn finish_viewer_read(
        &mut self,
        tab_id: &str,
        read: u64,
        result: Result<ViewerText, ReadFailure>,
        cx: &mut Context<Self>,
    ) {
        let landed = self
            .viewer_tabs
            .get_mut(tab_id)
            .is_some_and(|tab| tab.finish_read(read, result));
        if !landed {
            tracing::debug!(tab_id, read, "a viewer read landed for a tab that moved on");
            return;
        }
        self.highlight_viewer(tab_id, read, cx);
        self.parse_viewer_markdown(tab_id, read, cx);
        cx.notify();
    }

    /// Colours tab `tab_id`'s text, read `read`, on the background executor
    /// when its language has a grammar; past the highlighter's limits the
    /// text stays uncoloured.
    fn highlight_viewer(&mut self, tab_id: &str, read: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.viewer_tabs.get(tab_id) else {
            return;
        };
        let Some(text) = tab.text() else {
            return;
        };
        let Some(language) = text.language().filter(|id| syntax::has_grammar(id)) else {
            return;
        };
        let (text, cancel) = (Arc::clone(text), tab.highlight_cancel());
        let work = cx.background_executor().spawn(async move {
            let grammar = syntax::syntax_for(language)?;
            let deadline = Instant::now() + syntax::TIME_LIMIT;
            let joined = text.joined();
            match syntax::highlight(&joined, grammar, syntax::syntax_set(), deadline, &cancel) {
                Ok(spans) => Some(Arc::new(spans)),
                Err(reason) => {
                    tracing::debug!(language, ?reason, "viewer text left uncoloured");
                    None
                }
            }
        });
        let tab_id = tab_id.to_owned();
        cx.spawn(async move |this, cx| {
            let Some(spans) = work.await else {
                return;
            };
            // Fails only when the view is gone, and the tab with it.
            this.update(cx, |root, cx| {
                let kept = root
                    .viewer_tabs
                    .get_mut(&tab_id)
                    .is_some_and(|tab| tab.finish_highlight(read, spans));
                if kept {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Folds a viewer message in; returns whether nothing else is owed it.
    /// A viewer tab holds a file on this PC — a remote file reaches it as a
    /// fetched copy — so it lives in This PC's layout and asks only This PC:
    /// a remote host's open answer or error names nothing of theirs.
    pub(crate) fn on_viewer_message(
        &mut self,
        host: &crate::target::HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if *host != HostKey::Local {
            return false;
        }
        match msg {
            DaemonMessage::Welcome { .. } => {
                self.viewer_opens.reset();
                false
            }
            DaemonMessage::ViewerTabOpened { id, tab_id } => {
                let known = self.tabs.tab(tab_id).is_some();
                if let Some(activation) = self.viewer_opens.opened(id, tab_id, known, (self.now)())
                {
                    // Re-opening the active tab focuses it again too.
                    self.last_active_tab = None;
                    self.activate_viewer(&activation);
                    self.return_stranded_find_focus(&activation.tab_id, window, cx);
                    self.after_tabs_change(window, cx);
                }
                true
            }
            DaemonMessage::Error {
                message,
                request_id: Some(id),
                ..
            } if self.viewer_opens.failed(id) => {
                tracing::warn!("the daemon could not open a viewer tab: {message}");
                self.push_toast(
                    ToastKind::Error,
                    OPEN_FAILED_TITLE,
                    Some(message.clone()),
                    cx,
                );
                true
            }
            _ => false,
        }
    }

    /// Activates the tab an open named and moves its target line or
    /// heading; a tab whose read ended reads its file again, so the open
    /// shows the file as it is now, and the target applies once that read
    /// lands.
    fn activate_viewer(&mut self, activation: &Activation) {
        if let Some(tab) = self.viewer_tabs.get_mut(&activation.tab_id) {
            tab.reread();
            match &activation.target {
                Some(ViewerTarget::Line(line)) => tab.set_line_target(Some(*line)),
                Some(ViewerTarget::Anchor(slug)) => tab.set_anchor_target(slug.clone()),
                None => {}
            }
        }
        self.tabs.activate(&activation.tab_id);
    }

    /// Activates the tab an `OpenViewerTab` named before the tab list held
    /// it, once it does.
    pub(crate) fn activate_pending_viewer_tab(&mut self) {
        let now = (self.now)();
        let tabs = &self.tabs;
        let ready = self
            .viewer_opens
            .take_ready(|tab_id| tabs.tab(tab_id).is_some(), now);
        if let Some(activation) = ready {
            self.activate_viewer(&activation);
        }
    }

    /// Gives the keyboard to the active tab when it is a viewer tab; returns
    /// whether it was.
    pub(crate) fn focus_active_viewer_tab(&self, window: &mut Window, cx: &mut gpui::App) -> bool {
        let active_viewer = self
            .tabs
            .active_id()
            .is_some_and(|id| self.viewer_tabs.contains_key(id));
        if active_viewer {
            self.viewer_focus.focus(window, cx);
        }
        active_viewer
    }

    /// Viewer tab `tab_id`'s state.
    #[must_use]
    pub fn viewer_tab(&self, tab_id: &str) -> Option<&ViewerTab> {
        self.viewer_tabs.get(tab_id)
    }

    /// Whether viewer tab `tab_id` is the tab shown and holds the keyboard.
    #[must_use]
    pub fn viewer_tab_focused(&self, tab_id: &str, window: &Window) -> bool {
        self.tabs.active_id() == Some(tab_id)
            && self.viewer_tabs.contains_key(tab_id)
            && self.viewer_focus.is_focused(window)
    }

    /// Whether viewer tab `tab_id`'s find field holds the keyboard.
    #[must_use]
    pub fn viewer_find_focused(&self, tab_id: &str, window: &Window, cx: &App) -> bool {
        self.viewer_tabs
            .get(tab_id)
            .and_then(ViewerTab::find_bar)
            .is_some_and(|bar| bar.input.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Gives the keyboard back to tab `tab_id` when its find field holds it
    /// but the bar no longer shows.
    pub(crate) fn return_stranded_find_focus(
        &self,
        tab_id: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        let stranded = self.viewer_tabs.get(tab_id).is_some_and(|tab| {
            !tab.find_shows()
                && tab
                    .find_bar()
                    .is_some_and(|bar| bar.input.read(cx).focus_handle(cx).is_focused(window))
        });
        if stranded {
            self.viewer_focus.focus(window, cx);
        }
    }

    /// Ctrl+F on tab `tab_id`: the find bar shows, made the first time, and
    /// its field takes the keyboard; a rendered Markdown tab shows its
    /// source first. A tab with no text has no find.
    fn open_viewer_find(&mut self, tab_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.viewer_tabs.get_mut(tab_id) else {
            return;
        };
        if !tab.open_find() {
            return;
        }
        if tab.find_bar().is_none() {
            let input = cx.new(|cx| TextInput::new(String::new(), FIND_PLACEHOLDER, cx));
            let subscriptions = Self::watch_viewer_find(tab_id, &input, window, cx);
            tab.set_find_bar(FindBar::new(input, subscriptions));
        }
        if let Some(bar) = tab.find_bar() {
            bar.input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// Enter in the find field goes to the next match, Esc closes the bar,
    /// and every edit searches again.
    fn watch_viewer_find(
        tab_id: &str,
        input: &Entity<TextInput>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let (key_tab, edit_tab) = (tab_id.to_owned(), tab_id.to_owned());
        let keys = Self::subscribe_in_window(
            window,
            cx,
            input,
            move |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.step_viewer_find(&key_tab, true, cx),
                TextInputEvent::Cancel => this.close_viewer_find(&key_tab, window, cx),
            },
        );
        let edits = cx.subscribe(input, move |this, input, _: &TextChanged, cx| {
            let query = input.read(cx).text().to_owned();
            this.search_viewer(&edit_tab, &query, cx);
        });
        vec![keys, edits]
    }

    /// The find query of tab `tab_id` became `query`: the bar goes to the
    /// first match at or after the top line in view, scrolled to.
    fn search_viewer(&mut self, tab_id: &str, query: &str, cx: &mut Context<Self>) {
        let row_height = self.viewer_line_height();
        let Some(tab) = self.viewer_tabs.get_mut(tab_id) else {
            return;
        };
        let line = tab.set_find_query(query, top_line(tab.scroll(), row_height));
        scroll_to_match(tab, line, row_height);
        cx.notify();
    }

    /// The case toggle of tab `tab_id`'s find bar was pressed.
    fn toggle_viewer_find_case(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        let row_height = self.viewer_line_height();
        let Some(tab) = self.viewer_tabs.get_mut(tab_id) else {
            return;
        };
        let line = tab.toggle_find_case(top_line(tab.scroll(), row_height));
        scroll_to_match(tab, line, row_height);
        cx.notify();
    }

    /// Tab `tab_id`'s find bar goes to the next match, or the previous one
    /// when not `forward`, scrolled to.
    fn step_viewer_find(&mut self, tab_id: &str, forward: bool, cx: &mut Context<Self>) {
        let row_height = self.viewer_line_height();
        let Some(tab) = self.viewer_tabs.get_mut(tab_id) else {
            return;
        };
        let line = tab.step_find(forward);
        scroll_to_match(tab, line, row_height);
        cx.notify();
    }

    /// Closes tab `tab_id`'s find bar and gives the keyboard back to the
    /// tab.
    fn close_viewer_find(&mut self, tab_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .viewer_tabs
            .get_mut(tab_id)
            .is_some_and(ViewerTab::close_find)
        {
            self.viewer_focus.focus(window, cx);
            cx.notify();
        }
    }

    /// A find bar button of tab `tab_id` was pressed.
    fn press_viewer_find_button(
        &mut self,
        tab_id: &str,
        action: FindAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            FindAction::Prev => self.step_viewer_find(tab_id, false, cx),
            FindAction::Next => self.step_viewer_find(tab_id, true, cx),
            FindAction::MatchCase => self.toggle_viewer_find_case(tab_id, cx),
        }
    }

    /// The find keys on tab `tab_id`: Ctrl+F opens the bar or gives it the
    /// keyboard again; while it is open F3 and Enter go to the next match,
    /// with Shift the previous one (a plain Enter in the field comes as its
    /// submit). Returns whether the key was find's.
    fn on_viewer_find_key(
        &mut self,
        tab_id: &str,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mods = ks.modifiers;
        let ctrl_only = mods.control && !mods.shift && !mods.alt && !mods.platform;
        let shift_or_none = !mods.control && !mods.alt && !mods.platform;
        let open = self
            .viewer_tabs
            .get(tab_id)
            .is_some_and(ViewerTab::find_shows);
        let body_has_keys = self.viewer_focus.is_focused(window);
        match ks.key.as_str() {
            "f" if ctrl_only => self.open_viewer_find(tab_id, window, cx),
            "f3" if open && shift_or_none => self.step_viewer_find(tab_id, !mods.shift, cx),
            "enter" if open && shift_or_none && (mods.shift || body_has_keys) => {
                self.step_viewer_find(tab_id, !mods.shift, cx);
            }
            _ => return false,
        }
        true
    }

    /// A left press on line `line` of tab `tab_id`, with Shift when
    /// `extend`.
    fn press_viewer_line(
        &mut self,
        tab_id: &str,
        line: usize,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.viewer_tabs.get_mut(tab_id) {
            tab.press_line(line, extend);
            cx.notify();
        }
    }

    /// The pointer moved over tab `tab_id`'s body: a drag begun on a row
    /// extends the selection to the row level with the pointer, kept to the
    /// rows in view, so a drag past the list's edge stops at its edge row.
    fn drag_viewer_to(&mut self, tab_id: &str, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let row_height = self.viewer_line_height();
        let Some(tab) = self.viewer_tabs.get_mut(tab_id) else {
            return;
        };
        let held = event.pressed_button == Some(MouseButton::Left);
        if !held {
            tab.release_lines();
            return;
        }
        let (bounds, offset) = {
            let state = tab.scroll().0.borrow();
            (state.base_handle.bounds(), state.base_handle.offset())
        };
        let row = drag_row(
            (event.position.y - bounds.origin.y) / px(1.0),
            -offset.y / px(1.0),
            row_height,
            bounds.size.height / px(1.0),
            tab.line_count(),
        );
        if row.is_some_and(|row| tab.drag_over_line(row, held)) {
            cx.notify();
        }
    }

    /// The left button came up: a drag on tab `tab_id`'s rows ends,
    /// wherever it was released.
    fn release_viewer_lines(&mut self, tab_id: &str) {
        if let Some(tab) = self.viewer_tabs.get_mut(tab_id) {
            tab.release_lines();
        }
    }

    /// A viewer line's height, in px, from the terminal font's size.
    fn viewer_line_height(&self) -> f32 {
        (self.sidebar.ui_state().terminal_font.size * LINE_HEIGHT_RATIO).round()
    }

    /// The Source view's keys on tab `tab_id`: find's keys, then Ctrl+C
    /// copies the selected lines, and nothing when none is; Ctrl+A selects
    /// every line; Esc clears the selection, or with none closes the find
    /// bar.
    fn on_viewer_key(
        &mut self,
        tab_id: &str,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.on_viewer_find_key(tab_id, &event.keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        let Some(tab) = self.viewer_tabs.get_mut(tab_id) else {
            return;
        };
        let modifiers = event.keystroke.modifiers;
        let ctrl_only = modifiers.control && !modifiers.shift && !modifiers.alt;
        match event.keystroke.key.as_str() {
            "c" if ctrl_only => {
                if let Some(text) = tab.selected_text() {
                    self.copy_to_clipboard(&text, cx);
                }
                cx.stop_propagation();
            }
            "a" if ctrl_only => {
                if tab.select_all_lines() {
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "escape" if !modifiers.modified() && (tab.clear_selection() || tab.close_find()) => {
                cx.notify();
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// A header button of tab `tab_id` was pressed, or its row in the ⋯
    /// menu.
    pub(crate) fn press_viewer_button(
        &mut self,
        tab_id: &str,
        action: HeaderAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.viewer_tabs.get(tab_id) else {
            return;
        };
        let path = tab.path().to_owned();
        let origin = match tab.origin() {
            ViewerOrigin::Link => Some(Origin::Link),
            ViewerOrigin::Fetched => Some(Origin::Fetched),
            ViewerOrigin::NotAvailable => None,
        };
        let all = tab.text().map(|text| text.text().to_owned());
        let job = match action {
            HeaderAction::CopyPath => {
                self.copy_to_clipboard(&path, cx);
                return;
            }
            HeaderAction::CopyAll => {
                if let Some(all) = all {
                    self.copy_to_clipboard(&all, cx);
                }
                return;
            }
            HeaderAction::OpenDefault => OpenJob::DefaultApp {
                path: PathBuf::from(path),
                confirmed: false,
            },
            HeaderAction::Reveal => OpenJob::Reveal(PathBuf::from(path)),
        };
        let Some(origin) = origin else {
            tracing::debug!(tab_id, "a viewer tab's file is not on this connection");
            return;
        };
        let route = Route {
            then: Then::Nothing,
            origin,
        };
        self.open_by(job, route, window, cx);
    }

    /// Viewer tab `tab_id`'s body: the header, then the file's lines, or the
    /// banner that says why none show.
    pub(crate) fn viewer_tab_element(
        &self,
        tab_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = theme(cx);
        let (banner, lines) = self.viewer_body(tab_id, true, cx)?;
        let tab = self.viewer_tabs.get(tab_id)?;
        let body = viewer_body_id(tab_id);
        let (key_tab, move_tab) = (tab_id.to_owned(), tab_id.to_owned());
        let (up_tab, up_out_tab) = (tab_id.to_owned(), tab_id.to_owned());
        Some(
            div()
                .driver_id(move || body)
                .track_focus(&self.viewer_focus)
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    this.on_viewer_key(&key_tab, event, window, cx);
                }))
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    this.drag_viewer_to(&move_tab, event, cx);
                }))
                // Capture, so a child that stops the release cannot keep the
                // drag going; a release off the body ends it too.
                .capture_any_mouse_up(cx.listener(move |this, event: &MouseUpEvent, _, _| {
                    if event.button == MouseButton::Left {
                        this.release_viewer_lines(&up_tab);
                    }
                }))
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseUpEvent, _, _| {
                        this.release_viewer_lines(&up_out_tab);
                    }),
                )
                .flex()
                .flex_col()
                .flex_1()
                .size_full()
                .text_size(fonts::ui_px(cx, UI_TEXT_SIZE))
                .text_color(gpui::rgb(t.text))
                .child(viewer_header(
                    tab_id,
                    tab,
                    self.viewer_headers.get(tab_id).copied(),
                    cx,
                ))
                .children(viewer_find_bar(tab_id, tab, cx))
                .children(banner)
                .children(lines)
                .into_any_element(),
        )
    }

    /// Viewer tab `tab_id`'s banner that says why no lines show, and the
    /// file's lines or its rendered Markdown; `None` without the tab. A
    /// press on a line selects it only when `interactive`.
    pub(crate) fn viewer_body(
        &self,
        tab_id: &str,
        interactive: bool,
        cx: &mut Context<Self>,
    ) -> Option<(Option<Div>, Option<Div>)> {
        let t = theme(cx);
        let tab = self.viewer_tabs.get(tab_id)?;
        let banner = tab.note().map(|note| {
            let selector = format!("viewer-banner-{tab_id}");
            div()
                .driver_id(move || selector)
                .flex_none()
                .px(px(HEADER_PAD_LEFT))
                .py(px(10.0))
                .text_color(gpui::rgb(t.muted))
                .child(note)
        });
        let root = interactive.then(|| cx.entity().downgrade());
        let lines = tab.text().map(|text| match tab.markdown() {
            Some(MarkdownMode::Rendered) => match tab.markdown_doc() {
                Some((doc, blocks)) => self.viewer_markdown(tab_id, doc, blocks, &t),
                // The document is being parsed.
                None => div().flex_1(),
            },
            Some(MarkdownMode::Source) | None => self.viewer_lines(tab_id, tab, text, root, cx),
        });
        Some((banner, lines))
    }

    /// The file's lines in the terminal font, each under its line number,
    /// scrolled to the line an open asked for; a press or a drag on them
    /// updates `root`'s selection, and with no `root` a press selects
    /// nothing.
    fn viewer_lines(
        &self,
        tab_id: &str,
        tab: &ViewerTab,
        text: &Arc<ViewerText>,
        root: Option<WeakEntity<RootView>>,
        cx: &App,
    ) -> Div {
        let t = &theme(cx);
        let font = &self.sidebar.ui_state().terminal_font;
        let family = SharedString::from(
            font.family
                .clone()
                .unwrap_or_else(|| fonts::DEFAULT_FAMILY.to_owned()),
        );
        let digits = text.line_count().max(1).to_string().len();
        let gutter_width = gutter_width(digits, gutter_digit_width(cx, &family));
        let find = tab.find_shows().then(|| tab.find());
        let rows = Rows {
            tab_id: tab_id.to_owned(),
            text: Arc::clone(text),
            spans: tab.spans().cloned(),
            target: tab.jump_row(),
            selected: tab.selected_lines(),
            matches: find.map(|find| Arc::clone(find.matches())),
            current: find.and_then(|find| find.current_match().cloned()),
            line_height: self.viewer_line_height(),
            gutter_width,
            colors: TokenClass::ALL.map(|class| Hsla::from(gpui::rgb(class.color(t)))),
            theme: *t,
            press: root.map(|root| (root, self.viewer_focus.clone())),
        };
        if let Some(row) = tab.take_jump() {
            tab.scroll()
                .scroll_to_item_strict(row, ScrollStrategy::Center);
        }
        let list = uniform_list(
            ElementId::Name(SharedString::from(format!("viewer-lines-{tab_id}"))),
            text.line_count(),
            move |range, _, _| rows.render(range),
        )
        .track_scroll(tab.scroll())
        .size_full();
        div()
            .flex_1()
            .min_h(px(0.0))
            .font_family(family)
            .font_weight(crate::fonts::mono_weight())
            .text_size(px(font.size))
            .child(list)
    }
}

/// The width of the gutter for line numbers of `digits` digits, each
/// `digit_width` px wide: room for them and the pad right of them.
fn gutter_width(digits: usize, digit_width: f32) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a line number's digit count is tiny"
    )]
    let digits = digits as f32;
    (digits * digit_width).ceil() + GUTTER_PAD
}

/// A digit's advance at the gutter's size in `family`, as the text system
/// measures it, or the guess where the font gives none.
fn gutter_digit_width(cx: &App, family: &SharedString) -> f32 {
    let text = cx.text_system();
    let font_id = text.resolve_font(&gpui::Font {
        weight: fonts::mono_weight(),
        ..gpui::font(family.clone())
    });
    text.advance(font_id, px(GUTTER_TEXT_SIZE), '0')
        .map_or(GUTTER_TEXT_SIZE * DIGIT_WIDTH_RATIO, |size| {
            size.width / px(1.0)
        })
}

/// The row a drag reaches with the pointer `y` px below the line list's top,
/// the list scrolled `scrolled` px down, its rows `row_height` px tall in a
/// `viewport` px tall list of `count` rows: the row level with the pointer,
/// kept to the first and last rows in view; `None` with no row.
fn drag_row(y: f32, scrolled: f32, row_height: f32, viewport: f32, count: usize) -> Option<usize> {
    let last_row = count.checked_sub(1)?;
    if row_height <= 0.0 {
        return None;
    }
    let first_in_view = (scrolled / row_height).floor().max(0.0);
    let last_in_view = ((scrolled + viewport) / row_height).ceil() - 1.0;
    let row = ((y + scrolled) / row_height)
        .floor()
        .min(last_in_view)
        .max(first_in_view);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the row is floored and at least zero; past the text it is cut to the last row"
    )]
    let row = row as usize;
    Some(row.min(last_row))
}

/// The top line in view of a line list scrolled by `scroll`, its rows
/// `row_height` px tall.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the row is floored and at least zero"
)]
fn top_line(scroll: &UniformListScrollHandle, row_height: f32) -> usize {
    if row_height <= 0.0 {
        return 0;
    }
    let scrolled = -scroll.0.borrow().base_handle.offset().y / px(1.0);
    (scrolled / row_height).floor().max(0.0) as usize
}

/// Scrolls `tab`'s lines, `row_height` px tall, to put the match on `line`,
/// if any, in the middle, unless it is already wholly in view.
fn scroll_to_match(tab: &ViewerTab, line: Option<usize>, row_height: f32) {
    if let Some(line) = line
        && !row_in_view(tab.scroll(), row_height, line)
    {
        tab.scroll()
            .scroll_to_item_strict(line, ScrollStrategy::Center);
    }
}

/// Whether row `line`, its rows `row_height` px tall, lies wholly in view
/// in a line list scrolled by `scroll`; never before the list is laid out.
#[expect(
    clippy::cast_precision_loss,
    reason = "a row's offset in px stays far below f32's exact range"
)]
pub(crate) fn row_in_view(scroll: &UniformListScrollHandle, row_height: f32, line: usize) -> bool {
    let (offset, height) = {
        let state = scroll.0.borrow();
        (
            state.base_handle.offset(),
            state.base_handle.bounds().size.height,
        )
    };
    let top = -offset.y / px(1.0);
    let row_top = line as f32 * row_height;
    row_height > 0.0 && row_top >= top && row_top + row_height <= top + height / px(1.0)
}

/// The find bar under the header while it shows: the query field, the
/// count, the previous and next buttons and the case toggle.
fn viewer_find_bar(tab_id: &str, tab: &ViewerTab, cx: &mut Context<RootView>) -> Option<Div> {
    let t = theme(cx);
    if !tab.find_shows() {
        return None;
    }
    let input = tab.find_bar()?.input.clone();
    let find = tab.find();
    let case_on = find.case_sensitive();
    let buttons = FindAction::ALL.map(|action| find_button(tab_id, action, case_on, cx));
    let (bar, count) = (
        format!("viewer-find-{tab_id}"),
        format!("viewer-find-count-{tab_id}"),
    );
    Some(
        div()
            .driver_id(move || bar)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(fonts::ui_px(cx, FIND_BAR_HEIGHT))
            .pl(px(HEADER_PAD_LEFT))
            .pr(px(HEADER_PAD_RIGHT))
            .bg(gpui::rgb(t.surface))
            .border_b_1()
            .border_color(gpui::rgb(t.line))
            .child(
                div()
                    .flex_none()
                    .w(px(FIND_FIELD_WIDTH))
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(gpui::rgb(t.line_strong))
                    .child(input),
            )
            .child(
                div()
                    .driver_id(move || count)
                    .flex_none()
                    .min_w(px(FIND_COUNT_WIDTH))
                    .text_color(gpui::rgb(t.muted))
                    .child(find.label()),
            )
            .children(buttons),
    )
}

/// A find bar button; the case toggle is filled while case counts.
fn find_button(
    tab_id: &str,
    action: FindAction,
    case_on: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let selector = action.selector(tab_id);
    let button = if action == FindAction::MatchCase && case_on {
        primary_button(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            &selector,
            ButtonSize::Compact,
            true,
            Layer::Base,
            &theme(cx),
        )
    } else {
        outlined_button(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            &selector,
            ButtonSize::Compact,
            true,
            Layer::Base,
            &theme(cx),
        )
    };
    let tab_id = tab_id.to_owned();
    button
        .flex_none()
        .child(action.label())
        .tooltip(tooltip(action.tooltip()))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.press_viewer_find_button(&tab_id, action, cx);
        }))
}

/// The header: the file's name whole and its folder dimmed, the Rendered /
/// Source toggle of a Markdown tab, then the open and copy buttons, or the
/// ⋯ button that holds them once the header at its last measured bounds
/// `header` cannot show them beside the whole name.
fn viewer_header(
    tab_id: &str,
    tab: &ViewerTab,
    header: Option<Bounds<Pixels>>,
    cx: &mut Context<RootView>,
) -> Div {
    let t = theme(cx);
    let toggle = markdown_toggle(tab_id, tab, cx);
    let fold_at = header
        .filter(|header| header_fit(tab, toggle.is_some(), header.size.width, cx).folds())
        .map(|header| {
            point(
                header.right() - px(viewer_header_fit::PAD_RIGHT),
                header.bottom() + px(MENU_BELOW_HEADER),
            )
        });
    let selector = format!("viewer-header-{tab_id}");
    let row = div()
        .driver_id(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(viewer_header_fit::GAP))
        .h(fonts::ui_px(cx, HEADER_HEIGHT))
        .pl(px(HEADER_PAD_LEFT))
        .pr(px(HEADER_PAD_RIGHT))
        .bg(gpui::rgb(t.surface))
        .border_b_1()
        .border_color(gpui::rgb(t.line))
        .child(header_probe(tab_id, cx))
        .child(path_box(
            &PATH_IDS,
            tab.path(),
            &t,
            fonts::ui_px(cx, UI_TEXT_SIZE),
        ))
        .children(toggle);
    match fold_at {
        Some(at) => row.child(more_button(tab_id, at, cx)),
        None => row.children(
            HeaderAction::ALL
                .map(|action| header_button(tab_id, action, action_enabled(action, tab), cx)),
        ),
    }
}

/// Whether a header button, or its row in the ⋯ menu, can be pressed for
/// `tab`: the open buttons while the tab's file can be opened here, Copy
/// all once its text has loaded, Copy path always.
pub(crate) fn action_enabled(action: HeaderAction, tab: &ViewerTab) -> bool {
    match action {
        HeaderAction::OpenDefault | HeaderAction::Reveal => {
            tab.origin() != ViewerOrigin::NotAvailable
        }
        HeaderAction::CopyPath => true,
        HeaderAction::CopyAll => tab.text().is_some(),
    }
}

/// What `tab`'s header has to fit in `width`: its file name, its toggle
/// when `toggled`, and its action buttons, measured in the fonts and sizes
/// they are drawn in.
fn header_fit(tab: &ViewerTab, toggled: bool, width: Pixels, cx: &App) -> ViewerHeaderFit {
    let text = fonts::ui_px(cx, UI_TEXT_SIZE);
    let measure = |label: &str, weight: FontWeight| {
        text_width(
            cx,
            label,
            fonts::ui_family(cx),
            fonts::ui_weight(cx, weight),
            text,
        )
    };
    let button = |label: &str, weight: FontWeight| {
        measure(label, weight) + 2.0 * (COMPACT_BUTTON_PAD + COMPACT_BUTTON_BORDER)
    };
    let toggle = match tab.markdown().filter(|_| toggled) {
        Some(shown) => {
            let weight = |mode| {
                if mode == shown {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                }
            };
            button("Rendered", weight(MarkdownMode::Rendered))
                + button("Source", weight(MarkdownMode::Source))
                + TOGGLE_GAP
        }
        None => 0.0,
    };
    ViewerHeaderFit {
        width: width / px(1.0),
        text: text / px(1.0),
        name: measure(split_path(tab.path()).0, FontWeight::NORMAL),
        toggle,
        actions: HeaderAction::ALL
            .iter()
            .map(|action| button(action.label(), FontWeight::NORMAL))
            .collect(),
    }
}

/// Records the header's bounds of tab `tab_id` on the root view; a change
/// redraws the window after the frame, since gpui drops a notify made while
/// it draws.
fn header_probe(tab_id: &str, cx: &mut Context<RootView>) -> impl IntoElement {
    let root = cx.weak_entity();
    let tab_id = tab_id.to_owned();
    canvas(
        move |bounds, _, cx| {
            // Fails only when the root view is gone, and the header with it.
            let moved = root
                .update(cx, |root, _| {
                    root.viewer_headers.insert(tab_id, bounds) != Some(bounds)
                })
                .unwrap_or(false);
            if moved {
                cx.defer(move |cx| {
                    root.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The ⋯ button a narrow header shows in place of its actions: a press
/// opens their menu of tab `tab_id` with its top right corner at `at`.
fn more_button(tab_id: &str, at: Point<Pixels>, cx: &mut Context<RootView>) -> Stateful<Div> {
    let t = theme(cx);
    let tab_id = tab_id.to_owned();
    outlined_button(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        &format!("viewer-more-{tab_id}"),
        ButtonSize::Compact,
        true,
        Layer::Base,
        &t,
    )
    .flex_none()
    .child(
        svg()
            .path(SIDEBAR_MORE_ICON)
            .size(px(MORE_ICON_SIZE))
            .flex_none()
            .text_color(gpui::rgb(t.text_2)),
    )
    .tooltip(tooltip(MORE_TIP))
    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
        this.open_viewer_menu(&tab_id, at, window, cx);
    }))
}

/// A header button; a disabled open button's tooltip says why.
fn header_button(
    tab_id: &str,
    action: HeaderAction,
    enabled: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let button = outlined_button(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        &action.selector(tab_id),
        ButtonSize::Compact,
        enabled,
        Layer::Base,
        &theme(cx),
    )
    .flex_none()
    .child(action.label());
    if !enabled {
        let opens = matches!(action, HeaderAction::OpenDefault | HeaderAction::Reveal);
        return button.when(opens, |button| button.tooltip(tooltip(LOCAL_FILES_REASON)));
    }
    let tab_id = tab_id.to_owned();
    button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
        this.press_viewer_button(&tab_id, action, window, cx);
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gutter_fits_two_digits() {
        let width = gutter_width(2, 7.0);
        assert!(
            width >= 2.0 * 7.0 + GUTTER_PAD,
            "two 7 px digits and the pad fit in {width} px"
        );
    }

    #[test]
    fn the_gutter_holds_one_two_and_four_digits() {
        for (digits, count) in [(1, 1.0), (2, 2.0), (4, 4.0)] {
            let width = gutter_width(digits, 7.0);
            assert!(
                width >= count * 7.0 + GUTTER_PAD,
                "{digits} digits fit in {width} px"
            );
        }
    }
}
