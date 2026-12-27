//! The terminal pane: one daemon session rendered with `alacritty_terminal`,
//! with its input, resize, scroll and scrollback handling.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use alacritty_terminal::index::Side;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClipboardEntry, ClipboardItem, Context, CursorStyle,
    DispatchPhase, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Font,
    FontFeatureTag, FontFeatures, FontStyle, FontWeight, HitboxBehavior, Hsla, KeyDownEvent,
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Rgba, ScrollEvent, SharedString, Size, StrikethroughStyle,
    Subscription, Task, TextRun, UTF16Selection, UnderlineStyle, Window, WindowId, anchored,
    canvas, deferred, div, fill, font, outline, point, prelude::*, px, size,
};
use protocol::{
    AgentDescriptor, ClientMessage, ImagePaste, SessionMode, SessionSnapshot, ShiftEnter,
};

use crate::Clock;
use crate::clipboard_image;
use crate::driver_id::DriverId as _;
use crate::fonts::{self, FontSettings};
use crate::hosts::HostSender;
use crate::linear_card::Card;
use crate::linear_card_view::{self, CardActions};
use crate::links::{
    FollowFacts, IssueContext, LinkKind, LinkSegment, TerminalLink, click_follows,
    issue_identifier, selection_link, selection_reaches_beyond, tip_text,
};
use crate::mouse::{self, CellSize, ClickThrough, CopyOnSelect, Gesture, Tracker, ViewportCell};
use crate::net::NetCommand;
use crate::open::{self, LinkAction};
use crate::paste_upload;
use crate::scrollback_load::{
    PreLayoutLog, ReplyVerdict, ScrollbackLoad, State as LoadState, Step,
};
use crate::shell_marks::{ShellDot, ShellStatus};
use crate::term::prompt_nav::{self, Dir, Jump};
use crate::term::{BgSpan, GridSize, SYNC_TIMEOUT, ShellCommand, Snapshot, Terminal, TextSpan};
use crate::term_input::{self, DeadKeyFate, KeyAction, SessionContext};
use crate::text_input::{offset_from_utf16, offset_to_utf16};
use crate::theme::TerminalPalette;
use crate::ui_theme::{self, UiTheme};

/// `DSR 6`: the program asks where the cursor is and waits for the reply.
const CURSOR_POSITION_QUERY: &[u8] = b"\x1b[6n";

/// The width of the gutter left of a plain shell's grid, where the command
/// dots sit.
const GUTTER: f32 = 14.0;
/// A command dot's diameter, and its left edge in the gutter: 10px left of
/// the text.
const DOT: f32 = 8.0;
const DOT_LEFT: f32 = GUTTER - 10.0;
/// How far right of a dot's right edge its menu opens.
const MENU_GAP: f32 = 4.0;

/// Decides committed text before the pane types it: a keystroke to press
/// in its place, or `None` to type the text as it is.
pub type TypedFilter = Box<dyn FnMut(&str, &mut App) -> Option<Keystroke>>;

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches — host locality, query answering, a pending dead key, focus at the press — not one state"
)]
pub struct TerminalPane {
    /// The grid pane this terminal fills, which names its dots.
    pane_id: String,
    term: Terminal,
    focus: FocusHandle,
    /// Where everything the terminal sends goes: its session's host.
    tx: HostSender,
    /// Its session's host is not This PC.
    remote: bool,
    /// The time the scrollback load's timeouts and retries count from.
    now: Clock,
    attachment: Attachment,
    session: Option<SessionContext>,
    /// Wakes the scrollback load at its next timeout or retry.
    load_timer: Option<Task<()>>,
    /// Whether the terminal still holds the grid of a connection that
    /// dropped: it is drawn as it was until the new connection's scrollback
    /// reply replaces it, and nothing is written into it meanwhile.
    stale: bool,
    /// Whether the dropped connection's pane drew a gutter, kept while the
    /// terminal is stale so its grid keeps its size until the reply.
    stale_gutter: bool,
    /// A size held while the terminal was stale would have claimed the
    /// session: the scrollback load's end sends its size claimed. Taken by
    /// that send, sent or not, and dropped when the pane lets its session go.
    claim_at_load: bool,
    /// Wakes the pane when a synchronized update's timeout passes.
    sync_timer: Option<Task<()>>,
    /// Our deadline for the synchronized update that is pending, on the
    /// injected clock; `None` when none is pending.
    sync_deadline: Option<Instant>,
    scroll_accum: f32,
    /// The grid's top-left corner in the window and its cell size, from the
    /// last layout; mouse positions map to cells through it.
    layout: Option<(Point<Pixels>, CellSize)>,
    /// What the terminal wrote before the first layout, so that layout can
    /// replay it at the pane's own size.
    pre_layout: PreLayoutLog,
    /// The mouse gesture in progress (report or select) and its buttons.
    tracker: Tracker,
    /// The last cell a motion report named, so a move inside a cell sends
    /// nothing.
    last_motion: Option<(usize, usize)>,
    /// Whether this pane held the keyboard when the press now being handled
    /// began. Read in the capture phase, since a palette's close can hand
    /// focus back to this pane before the press reaches `on_mouse_down`.
    focused_at_press: bool,
    /// Whether the press now being handled began on a pane that is not the
    /// tab's focused one, which the grid records before the press reaches
    /// this pane. Read in `on_mouse_down`.
    inactive_pane_at_press: bool,
    /// Whether the phone's on-screen keyboard is up over this terminal: a
    /// tap on it then puts the keyboard away and goes no further.
    phone_keyboard_up: bool,
    /// Whether this pane may size the session's PTY yet.
    size_gate: SizeGate,
    /// Whether this pane answers its session's terminal queries: one pane
    /// per session does, so the child gets each answer once.
    answers_queries: bool,
    /// The IME composition in progress (or a pending dead key), drawn at
    /// the cursor and never sent: only the text it commits is.
    marked: Option<String>,
    /// Whether `marked` is a dead key's accent rather than an IME
    /// composition: keys still reach [`Self::on_key`] while it is pending.
    dead_key: bool,
    /// The character of the last key-down left to the text input, which a
    /// dead key's mark repeats.
    last_key_char: Option<String>,
    /// Turns committed text into a keystroke first, while set: the phone's
    /// sticky Ctrl.
    typed_filter: Option<TypedFilter>,
    /// Drops the composition when the pane loses focus in the window it
    /// draws in, named by its id: a pane moved to another window (a
    /// pop-out, or back) subscribes again there.
    blur: Option<(WindowId, Subscription)>,
    /// The font the pane draws with.
    font: FontSettings,
    /// `font`'s family resolved against the installed fonts, once measured.
    family: Option<SharedString>,
    /// The folders the session's relative link paths resolve against.
    base_dirs: Vec<String>,
    /// The pane's host's Linear context, which issue links are read against.
    issues: IssueContext,
    /// Whether a Ctrl+click on a log of the pane's host follows it in a tab,
    /// as the root last said.
    follows_logs: bool,
    /// Link mode and the link under the mouse.
    links: LinkHover,
    /// The issue link under the pointer, its rest timer and the Linear
    /// card shown.
    card: IssueCard,
    /// Whether this is the phone's terminal, whose links open on a tap with
    /// no modifier and are underlined at all times; a desktop pane's stays
    /// false.
    phone_links: bool,
    /// The viewport cell a press on a link began on, and the link, while the
    /// phone's tap on it waits for its release.
    phone_tap: Option<((usize, usize), TerminalLink)>,
    /// The phone's underlined cells of every link on screen, keyed by the
    /// content generation and the scroll offset they were read at.
    visible_links: RefCell<Option<VisibleLinks>>,
    /// Bumped whenever the terminal's content may have changed: output,
    /// history, a resize or a fresh terminal. Keys the hover's link cache.
    content_generation: u64,
    /// The terminal's palette, which every fresh terminal is given.
    palette: TerminalPalette,
    /// The frame band's colour around the terminal; `None` follows the
    /// terminal's background.
    frame: Option<Rgb>,
    /// The frame band's width in px; the terminal's background fills the
    /// rest of the padding.
    frame_width: u16,
}

/// Ctrl+hover state: whether Ctrl is held, the viewport cell (row, column)
/// under the mouse while it is over this pane's grid, and the last link
/// detection.
#[derive(Debug, Default)]
struct LinkHover {
    active: bool,
    cell: Option<(usize, usize)>,
    cache: RefCell<Option<CachedLinks>>,
    /// The issue links on screen, always underlined, keyed by the content
    /// generation and the display offset they were read at.
    underlined: RefCell<Option<UnderlinedIssues>>,
    /// The spaced readings found to exist, newest last, kept across cache
    /// rebuilds so that new output elsewhere, or a hover on another row of
    /// the same path, keeps the widened link.
    confirmed: Vec<Confirmed>,
}

/// How long the pointer rests on an issue link before its card shows.
const CARD_REST: Duration = Duration::from_millis(500);

/// The Linear card's state: the issue link under the pointer, Ctrl held or
/// not; the rest timer armed for it; the card shown and what it shows.
#[derive(Default)]
struct IssueCard {
    under: Option<TerminalLink>,
    /// The display offset the grid rows of `under` and of the shown card's
    /// link are stated at; [`TerminalPane::rebase_card`] restates them at
    /// the offset now.
    offset: usize,
    /// When the rest on `under` shows its card, on the injected clock.
    deadline: Option<Instant>,
    timer: Option<Task<()>>,
    shown: Option<ShownCard>,
    /// The pointer is over the card.
    on_card: bool,
    /// What the root says the card shows; `None` until it says.
    model: Option<Card>,
}

/// A card being shown: its link, whether only Ctrl showed it, where it
/// sits, and the content generation and display offset its link was read
/// at.
struct ShownCard {
    link: TerminalLink,
    by_ctrl: bool,
    at: Point<Pixels>,
    read_at: (u64, usize),
}

/// The issue links on screen and the content generation and display offset
/// they were read at.
type UnderlinedIssues = ((u64, usize), Vec<TerminalLink>);

/// The viewport cells of one row of a link: its row, its columns, and the
/// link's kind, which picks its underline's colour on the phone.
type LinkCell = (usize, Range<usize>, LinkKind);

/// One row's run of underlined cells: its row, its columns, and the
/// underline's colour, the text's own colour when `None`.
type UnderlineCell = (usize, Range<usize>, Option<u32>);

/// The cells of every link on the phone's screen, row by row, as they were
/// read at `key`: the pane's content generation and its scroll offset.
#[derive(Debug)]
struct VisibleLinks {
    key: (u64, usize),
    cells: Vec<LinkCell>,
}

/// How many confirmed readings a pane keeps.
const CONFIRMED_LIMIT: usize = 16;

/// A spaced reading found to exist: its text and the text of each grid row
/// it takes, top first. A rebuilt cache takes it again only while those
/// rows still hold that text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Confirmed {
    text: String,
    rows: Vec<String>,
}

/// The links around one grid line, kept while the terminal's content stays
/// the same.
#[derive(Debug)]
struct CachedLinks {
    /// The pane's content generation and the hovered grid line.
    key: (u64, i32),
    links: Vec<TerminalLink>,
    /// The first segment of each link whose spaced readings were sent to be
    /// checked, so each is checked once.
    checked: Vec<LinkSegment>,
    /// The grid line and text of each row the links were read from.
    rows: Vec<(i32, String)>,
}

impl CachedLinks {
    /// The cache for `links`. A spaced reading that takes a cell of a
    /// hyperlink is dropped: the hyperlink's own target wins.
    fn new(key: (u64, i32), mut links: Vec<TerminalLink>) -> Self {
        let hyperlinks: Vec<TerminalLink> = links
            .iter()
            .filter(|link| link.hyperlink)
            .cloned()
            .collect();
        for link in &mut links {
            link.spaced.retain(|reading| {
                !hyperlinks
                    .iter()
                    .any(|hyperlink| shares_a_cell(hyperlink, reading))
            });
        }
        Self {
            key,
            links,
            checked: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// [`Self::new`] for links read from `rows`, with every `confirmed`
    /// reading whose rows still hold the same text taken again.
    fn rebuilt(
        key: (u64, i32),
        links: Vec<TerminalLink>,
        rows: Vec<(i32, String)>,
        confirmed: &[Confirmed],
    ) -> Self {
        let mut cached = Self::new(key, links);
        cached.rows = rows;
        let found: Vec<TerminalLink> = cached
            .links
            .iter()
            .flat_map(|link| &link.spaced)
            .filter(|reading| {
                cached
                    .confirmed(reading)
                    .is_some_and(|reading| confirmed.contains(&reading))
            })
            .cloned()
            .collect();
        for reading in found {
            cached.replace_with(reading);
        }
        cached
    }

    /// `reading` as a confirmed reading: its text and its rows' text, when
    /// the cache holds every row it takes.
    fn confirmed(&self, reading: &TerminalLink) -> Option<Confirmed> {
        let mut lines: Vec<i32> = reading.segments.iter().map(|segment| segment.row).collect();
        lines.dedup();
        let rows = lines
            .iter()
            .map(|line| {
                self.rows
                    .iter()
                    .find(|(row, _)| row == line)
                    .map(|(_, text)| text.clone())
            })
            .collect::<Option<Vec<String>>>()?;
        Some(Confirmed {
            text: reading.text.clone(),
            rows,
        })
    }

    /// The checks the cell at grid (`line`, `col`) asks for: the spaced
    /// readings of every link whose own cells or readings take the cell, the
    /// link whose own cells take it first, each link's only once; marks them
    /// sent.
    fn spaced_to_check(&mut self, line: i32, col: usize) -> Vec<SpacedCheck> {
        let own = self.links.iter().filter(|link| link.covers(line, col));
        let by_reading = self.links.iter().filter(|link| {
            !link.covers(line, col) && link.spaced.iter().any(|reading| reading.covers(line, col))
        });
        let checks: Vec<SpacedCheck> = own
            .chain(by_reading)
            .filter(|link| !link.spaced.is_empty())
            .filter_map(|link| {
                let origin = *link.segments.first()?;
                (!self.checked.contains(&origin)).then(|| SpacedCheck {
                    key: self.key,
                    origin,
                    spaced: link.spaced.clone(),
                    base_dirs: Vec::new(),
                })
            })
            .collect();
        self.checked.extend(checks.iter().map(|check| check.origin));
        checks
    }

    /// Puts `widened`, a spaced reading found to exist, in place of the link
    /// starting at `origin` and every link it overlaps. Dropped, returning
    /// `false`, when the answer is stale ([`Self::answers`]), the link
    /// under the cell hovered now (`hovered`, in grid coordinates) would be
    /// replaced without the cell being on the widened link, or the widened
    /// link would take a hyperlink's cell.
    fn widen(
        &mut self,
        key: (u64, i32),
        origin: LinkSegment,
        hovered: Option<(i32, usize)>,
        widened: TerminalLink,
    ) -> bool {
        if !self.answers(key, origin) || !self.leaves_hover(hovered, &widened) {
            return false;
        }
        self.replace_with(widened)
    }

    /// Whether a check sent under `key` for the link starting at `origin`
    /// is answered by this cache: the content and the hovered line are the
    /// same, and the link is still here.
    fn answers(&self, key: (u64, i32), origin: LinkSegment) -> bool {
        self.key == key
            && self
                .links
                .iter()
                .any(|link| link.segments.first() == Some(&origin))
    }

    /// Whether putting `widened` in place keeps what the cell at `hovered`
    /// shows: the cell is on `widened`, or the link under it, if any, is not
    /// one `widened` replaces.
    fn leaves_hover(&self, hovered: Option<(i32, usize)>, widened: &TerminalLink) -> bool {
        let Some((line, col)) = hovered else {
            return true;
        };
        widened.covers(line, col)
            || !self
                .links
                .iter()
                .any(|link| link.covers(line, col) && shares_a_cell(link, widened))
    }

    /// Puts `reading` in place of every link it shares a cell with, unless
    /// one is a hyperlink.
    fn replace_with(&mut self, reading: TerminalLink) -> bool {
        let over_hyperlink = self
            .links
            .iter()
            .any(|link| link.hyperlink && shares_a_cell(link, &reading));
        if over_hyperlink {
            return false;
        }
        self.links.retain(|link| !shares_a_cell(link, &reading));
        self.links.push(reading);
        true
    }
}

/// Whether two links take any cell in common.
fn shares_a_cell(a: &TerminalLink, b: &TerminalLink) -> bool {
    a.segments.iter().any(|first| {
        b.segments.iter().any(|second| {
            first.row == second.row
                && first.start_column < second.end_column
                && second.start_column < first.end_column
        })
    })
}

/// A hovered link's spaced readings, for the root to check on disk: the
/// cache key and the first segment of the link they were read from, so a
/// stale answer is dropped, and the folders the session's paths resolve
/// against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpacedCheck {
    pub key: (u64, i32),
    pub origin: LinkSegment,
    pub spaced: Vec<TerminalLink>,
    pub base_dirs: Vec<String>,
}

/// The session the pane shows, and the load of its scrollback. Only the
/// first scrollback reply after an attach is written: a later one answers an
/// earlier attach of the same session and would replay its history over the
/// live screen. The one exception is the daemon's resync, a reply without a
/// request id after the load finished: it starts the pane over as an attach,
/// and is written to the fresh terminal.
#[derive(Debug, Default)]
struct Attachment {
    session_id: Option<String>,
    load: Option<ScrollbackLoad>,
}

impl Attachment {
    fn attach(&mut self, session_id: String, now: Instant) {
        self.session_id = Some(session_id);
        self.load = Some(ScrollbackLoad::start(now));
    }

    fn take(&mut self) -> Option<String> {
        self.load = None;
        self.session_id.take()
    }
}

/// How long after the pane's last keyboard or pointer input its `Resize`
/// still claims the session's size.
const CLAIM_WINDOW: Duration = Duration::from_secs(5);

/// Whether the pane may size its session's PTY: only once a layout pass has
/// measured its real size, and only while it drives the session's size. A
/// size it sends claims the session over other clients when the pane had
/// input within [`CLAIM_WINDOW`], when it is the first changed measure
/// after this client resized the pane (the window, a split divider, the
/// sidebar or a font size), or when the user bound the pane's session in
/// this client since the pane last sent a size. The pane's window gaining
/// focus claims too: a measured pane sends its size claimed at once, an
/// unmeasured one at its first measure. That focus claim is kept across a
/// reconnect, and dropped when the pane lets its session go, stops driving,
/// or its window loses focus. An attach, a reconnect, a tab
/// switch, a pane or tab focus change inside a window and another client's
/// layout or appearance change do not claim.
#[derive(Debug, Default, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is a separate fact a size send reads, cleared at its own moment"
)]
struct SizeGate {
    measured: bool,
    driving: bool,
    /// This client resized the pane, and the pane has not measured since.
    resized: bool,
    /// The user bound this pane's session in this client, so the next size
    /// the pane sends claims it.
    bound: bool,
    /// The pane's window gained focus, so the next size the pane sends
    /// claims; kept across a reconnect reset.
    focus: bool,
    /// When the pane last had keyboard or pointer input.
    last_input: Option<Instant>,
    /// Where the pointer last moved over the pane, so a move event at the
    /// same pixel (a resting cursor) is not input.
    last_pointer: Option<Point<Pixels>>,
}

impl SizeGate {
    /// Whether a size sent at `now` claims the session: the pane had input
    /// within [`CLAIM_WINDOW`].
    fn claims(self, now: Instant) -> bool {
        self.last_input
            .is_some_and(|at| now.saturating_duration_since(at) <= CLAIM_WINDOW)
    }

    /// The pane had input at `now`. Returns whether to send the size again,
    /// now claimed: when the pane had no input within [`CLAIM_WINDOW`].
    fn note_input(&mut self, now: Instant) -> bool {
        let idle = !self.claims(now);
        self.last_input = Some(now);
        idle
    }

    /// The pane let its session go: input to it does not claim the next.
    fn forget_input(&mut self) {
        self.last_input = None;
        self.last_pointer = None;
    }

    /// The pointer moved over the pane to `position` at `now`: input only
    /// when it left the pixel it was last seen at. The first position seen
    /// only records where the pointer is. Returns what
    /// [`Self::note_input`] does, or false when the move was no input.
    fn note_pointer(&mut self, position: Point<Pixels>, now: Instant) -> bool {
        let previous = self.last_pointer.replace(position);
        match previous {
            Some(previous) if previous != position => self.note_input(now),
            _ => false,
        }
    }

    /// A layout pass measured the grid, `changed` from the last measure.
    /// Returns `Some(claim)` when to send the size: the first measure always
    /// does, since nothing was sent before it. A changed size claims when
    /// this client resized the pane; the measure uses up that resize
    /// whether or not the size changed.
    fn measure(&mut self, changed: bool) -> Option<bool> {
        let first = !self.measured;
        let claim = changed && self.resized;
        self.resized = false;
        self.measured = true;
        (self.driving && (first || changed)).then_some(claim)
    }

    /// This client resized the pane: its next changed measure claims.
    fn mark_resized(&mut self) {
        self.resized = true;
    }

    /// The pane changed hands or connections: a resize marked before it
    /// does not claim what follows.
    fn drop_resized(&mut self) {
        self.resized = false;
    }

    /// The user bound this pane's session in this client: the next size the
    /// pane sends claims.
    fn mark_bound(&mut self) {
        self.bound = true;
    }

    /// Takes whether the user bound this pane's session in this client, so
    /// the size being sent claims it.
    fn take_bound(&mut self) -> bool {
        std::mem::take(&mut self.bound)
    }

    /// The pane changed hands or connections: a bind before it does not
    /// claim what follows.
    fn drop_bound(&mut self) {
        self.bound = false;
    }

    /// The pane's window gained focus: the next size the pane sends claims.
    fn mark_focus(&mut self) {
        self.focus = true;
    }

    /// Takes whether the pane's window gained focus since the pane last
    /// sent a size, so the size being sent claims.
    fn take_focus(&mut self) -> bool {
        std::mem::take(&mut self.focus)
    }

    /// The pane let its session go, stopped driving, or its window lost
    /// focus: a focus gain before it does not claim what follows.
    fn drop_focus(&mut self) {
        self.focus = false;
    }

    /// A new connection: a resize or a bind marked before it does not claim
    /// what follows, while a focus gain still does.
    fn reset_for_reconnect(&mut self) {
        self.drop_resized();
        self.drop_bound();
    }

    /// Returns whether to send the size now: when the pane takes over with
    /// a measured size. A pane that stops driving drops its focus claim.
    fn set_driving(&mut self, driving: bool) -> bool {
        let takes_over = driving && !self.driving;
        self.driving = driving;
        if !driving {
            self.drop_focus();
        }
        takes_over && self.measured
    }

    fn allows(self) -> bool {
        self.measured && self.driving
    }
}

/// A daemon scrollback reply, which the root hands to every pane showing the
/// session it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollbackReply {
    /// The session the history belongs to.
    pub session_id: String,
    /// The history, base64-encoded.
    pub data_b64: String,
    /// Whether the daemon's scrollback ring had dropped bytes before it.
    pub truncated: bool,
    /// The `LoadScrollback` request the reply answers, when it names one.
    pub request_id: Option<String>,
    /// The daemon restarted the session's output forwarder with this reply.
    pub forwarder_restarted: bool,
}

/// What a pane asks of the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneEvent {
    /// The scrollback request `request_id` timed out and retry `attempt` is
    /// due.
    ScrollbackRetry {
        session_id: String,
        attempt: usize,
        request_id: Option<String>,
    },
    /// The pane made a copy, or the program stored one (OSC 52): the root
    /// puts it on the clipboard and shows the chip.
    Copied { text: String },
    /// Ctrl+click picked `link`; a path in it resolves against
    /// `base_dirs`, the folders of `session`, the pane's session.
    /// `action`: what to do with a path: its app on a Ctrl+click, or the
    /// link menu's pick. `at`: where the click landed, in window
    /// coordinates, where a path found in several folders offers the menu
    /// that picks among them.
    OpenLink {
        link: TerminalLink,
        base_dirs: Vec<String>,
        session: Option<String>,
        action: LinkAction,
        at: Point<Pixels>,
    },
    /// Ctrl+Shift+click or Ctrl+right-click picked the path `link`: the root
    /// opens the link menu at `at`, in window coordinates, whose pick opens
    /// it as [`PaneEvent::OpenLink`] would.
    LinkMenu {
        link: TerminalLink,
        base_dirs: Vec<String>,
        session: Option<String>,
        at: Point<Pixels>,
    },
    /// Ctrl+hover reached a path with spaced readings: the root checks them
    /// in a pane that opens files here, and widens the link to the first
    /// that exists through [`TerminalPane::widen_link`].
    CheckSpacedLink(SpacedCheck),
    /// A left press on the gutter dot at `index` (top first): the root opens
    /// that command's menu at `at`, in window coordinates.
    ShellDotMenu {
        pane_id: String,
        index: usize,
        at: Point<Pixels>,
    },
    /// The pane in a remote agent session pasted an image: the root uploads
    /// it to the host and pastes the returned path back.
    PasteImage {
        session_id: String,
        name: String,
        bytes: Vec<u8>,
    },
    /// The pointer entered the cells of Linear issue `identifier`: the root
    /// asks the pane's host for it, unless a request for it is in flight.
    AskLinearIssue { identifier: String },
    /// The pane shows the Linear card of `identifier`, detected with web
    /// address `web_url`: the root hands it what the card shows through
    /// [`TerminalPane::set_linear_card`] and drops any other pane's card.
    ShowLinearCard { identifier: String, web_url: String },
    /// The pane hid its Linear card.
    HideLinearCard,
    /// The user typed or pasted while the pane's host was not connected:
    /// nothing was sent, and the root says so.
    InputNotSent,
}

impl EventEmitter<PaneEvent> for TerminalPane {}

impl TerminalPane {
    /// The id of the slot that holds this terminal, which its events name.
    pub(crate) fn pane_id(&self) -> &str {
        &self.pane_id
    }

    /// The slot holding this terminal was re-keyed to `pane_id`, as a
    /// session pop-out's is when its session restarts.
    pub(crate) fn set_pane_id(&mut self, pane_id: String) {
        self.pane_id = pane_id;
    }

    /// The terminal now shows a session of another host: what it sends goes
    /// to `tx` from now on; `remote` when that host is not This PC.
    pub(crate) fn set_sender(&mut self, tx: HostSender, remote: bool) {
        self.tx = tx;
        self.remote = remote;
    }

    pub fn new(
        pane_id: String,
        tx: HostSender,
        remote: bool,
        now: Clock,
        font: FontSettings,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            pane_id,
            term: Terminal::new(GridSize { cols: 80, rows: 24 }, CursorShape::Block),
            focus: cx.focus_handle(),
            tx,
            remote,
            now,
            attachment: Attachment::default(),
            session: None,
            load_timer: None,
            stale: false,
            stale_gutter: false,
            claim_at_load: false,
            sync_timer: None,
            sync_deadline: None,
            scroll_accum: 0.0,
            layout: None,
            pre_layout: PreLayoutLog::default(),
            tracker: Tracker::default(),
            last_motion: None,
            focused_at_press: false,
            inactive_pane_at_press: false,
            phone_keyboard_up: false,
            size_gate: SizeGate::default(),
            answers_queries: false,
            marked: None,
            dead_key: false,
            last_key_char: None,
            typed_filter: None,
            blur: None,
            font: font.normalized(),
            family: None,
            base_dirs: Vec::new(),
            issues: IssueContext::default(),
            follows_logs: false,
            links: LinkHover::default(),
            card: IssueCard::default(),
            phone_links: false,
            phone_tap: None,
            visible_links: RefCell::new(None),
            content_generation: 0,
            palette: TerminalPalette::default(),
            frame: None,
            frame_width: crate::appearance::DEFAULT_FRAME_WIDTH,
        }
    }

    /// Paints the terminal with `palette`, and a band `frame_width` px wide
    /// round it in `frame`, or in the terminal's background when `frame` is
    /// `None`. A new palette repaints every row already drawn; a new width
    /// only redraws, since the text's inset never changes.
    pub fn set_colors(
        &mut self,
        palette: TerminalPalette,
        frame: Option<Rgb>,
        frame_width: u16,
        cx: &mut Context<Self>,
    ) {
        if palette == self.palette && frame == self.frame && frame_width == self.frame_width {
            return;
        }
        if palette != self.palette {
            self.palette = palette;
            self.term.set_palette(palette);
            self.content_changed();
        }
        self.frame = frame;
        // The band lives inside the fixed padding, so a width past the range is drawn at its end.
        self.frame_width = frame_width.min(*protocol::TERMINAL_FRAME_WIDTHS.end());
        cx.notify();
    }

    /// The frame band's width in px.
    pub fn frame_width(&self) -> u16 {
        self.frame_width
    }

    /// What the pane fills: the terminal's area with the terminal's
    /// background (a program's `OSC 11` included), and the frame band
    /// round it with the frame colour, which follows that background when
    /// unset. At a width of 0 no band is drawn, so the ring is that
    /// background too.
    pub fn fills(&self) -> (Rgb, Rgb) {
        let background = self.term.background();
        let ring = if self.frame_width == 0 {
            background
        } else {
            self.frame.unwrap_or(background)
        };
        (background, ring)
    }

    /// The terminal's background and default text colour as it paints them.
    pub fn terminal_colors(&self) -> (Rgb, Rgb) {
        let snapshot = self.term.snapshot();
        (snapshot.background, snapshot.foreground)
    }

    /// The colour the text in visible cell (`row`, `col`) paints in; `None`
    /// for a cell with no text.
    pub fn cell_foreground(&self, row: usize, col: usize) -> Option<Rgb> {
        self.term
            .snapshot()
            .text
            .into_iter()
            .find(|span| {
                span.row == row && (span.col..span.col + span.text.chars().count()).contains(&col)
            })
            .map(|span| span.fg)
    }

    pub fn session_id(&self) -> Option<&str> {
        self.attachment.session_id.as_deref()
    }

    /// The font the pane draws with.
    pub fn font(&self) -> &FontSettings {
        &self.font
    }

    /// Whether the program asked for application-cursor mode (DECCKM), in
    /// which the arrows send `ESC O x` instead of `ESC [ x`.
    pub fn app_cursor(&self) -> bool {
        self.term.app_cursor()
    }

    /// What Shift+Enter sends to the pane's session: its agent's choice, or
    /// a shell's `\` + CR.
    pub fn shift_enter(&self) -> ShiftEnter {
        self.session
            .map_or(ShiftEnter::BackslashCr, |session| session.shift_enter)
    }

    /// Whether the pane holds a selection of its terminal's text.
    pub fn has_selection(&self) -> bool {
        self.term.has_selection()
    }

    /// Draws with `settings` from the next frame, which re-measures the grid
    /// and resizes the PTY to fit.
    ///
    /// `by_user` says this client's own font change caused it, so a new size
    /// resizes the pane as the user's action.
    pub fn set_font(&mut self, settings: FontSettings, by_user: bool, cx: &mut Context<Self>) {
        let settings = settings.normalized();
        if settings == self.font {
            return;
        }
        if by_user && settings.size.to_bits() != self.font.size.to_bits() {
            self.size_gate.mark_resized();
        }
        self.font = settings;
        self.family = None;
        cx.notify();
    }

    /// The family the pane's font resolves to, resolved once per font.
    fn resolved_family(&mut self, window: &Window) -> SharedString {
        if let Some(family) = &self.family {
            return family.clone();
        }
        let available = fonts::available_families(window.text_system());
        let requested = self.font.family.as_deref().unwrap_or(fonts::DEFAULT_FAMILY);
        let family = fonts::resolve_family(Some(requested), &available);
        if !family.eq_ignore_ascii_case(requested) {
            tracing::warn!("terminal font {requested:?} is not installed; using {family:?}");
        }
        self.family = Some(family.clone());
        family
    }

    /// The visible screen, one string per row with trailing blanks trimmed.
    pub fn grid_text(&self) -> Vec<String> {
        let snapshot = self.term.snapshot();
        let mut rows = vec![String::new(); self.term.size().rows];
        for span in &snapshot.text {
            let Some(row) = rows.get_mut(span.row) else {
                continue;
            };
            let filled = row.chars().count();
            if filled < span.col {
                row.extend(std::iter::repeat_n(' ', span.col - filled));
            }
            row.push_str(&span.text);
        }
        rows.iter().map(|row| row.trim_end().to_owned()).collect()
    }

    /// The visible screen as one string, a soft-wrapped line joined with no
    /// newline where it wrapped.
    pub fn visible_text(&self) -> String {
        self.term.visible_text()
    }

    /// The marked text drawn at the cursor, if any.
    pub fn preedit(&self) -> Option<&str> {
        self.marked.as_deref()
    }

    /// The cursor shape the next paint draws.
    pub fn cursor_shape(&self) -> CursorShape {
        self.term.snapshot().cursor_shape
    }

    /// The dots the gutter draws: the finished commands whose prompt row is
    /// on screen, top first, and none for a pane with no gutter.
    pub fn shell_dots(&self) -> Vec<ShellDot> {
        if self.has_gutter() {
            self.term.shell_dots()
        } else {
            Vec::new()
        }
    }

    /// Whether the prompt button for `dir` has somewhere to scroll.
    pub(crate) fn can_jump(&self, dir: Dir) -> bool {
        self.prompt_target(dir).is_some()
    }

    /// Scrolls the prompt the button for `dir` names to the top row, or to
    /// the live screen past the newest. The terminal scrolls itself, never
    /// the child, so this works under mouse reporting too.
    pub(crate) fn jump_prompt(&mut self, dir: Dir, cx: &mut Context<Self>) {
        let Some(jump) = self.prompt_target(dir) else {
            return;
        };
        match jump {
            Jump::Line(line) => self.term.scroll_to_line(line),
            Jump::Bottom => self.term.scroll_to_bottom(),
        }
        cx.notify();
    }

    /// Where the prompt button for `dir` scrolls to, from the top row.
    fn prompt_target(&self, dir: Dir) -> Option<Jump> {
        let offset = self.term.display_offset();
        let top = i32::try_from(offset).map_or(i32::MIN, |offset| -offset);
        prompt_nav::target(&self.prompt_lines(), top, offset == 0, dir)
    }

    /// The grid lines of the prompts the owner sent: a plain shell's OSC 133
    /// prompts, an agent's `❯ ` rows, none for any other pane.
    fn prompt_lines(&self) -> Vec<i32> {
        match self.session.map(|session| session.mode) {
            Some(SessionMode::PlainShell) => self.term.shell_prompt_lines(),
            Some(SessionMode::Interactive) => self.term.prompt_lines(),
            _ => Vec::new(),
        }
    }

    /// The finished command the gutter dot at `index` stands for, as its
    /// menu shows it.
    #[must_use]
    pub fn shell_command(&self, index: usize) -> Option<ShellCommand> {
        self.term.shell_command(index)
    }

    /// Whether the pane keeps a gutter for command dots: a plain shell's
    /// does, and so does an agent session's once its agent has exited back
    /// to its shell. A stale pane with no session keeps the gutter the
    /// dropped connection's pane drew.
    fn has_gutter(&self) -> bool {
        self.session
            .map_or(self.stale && self.stale_gutter, SessionContext::keeps_marks)
    }

    /// Whether the pane draws a gutter for command dots.
    #[must_use]
    pub fn shows_gutter(&self) -> bool {
        self.has_gutter()
    }

    /// Whether `position` is in the gutter left of the grid.
    fn in_gutter(&self, position: Point<Pixels>) -> bool {
        self.has_gutter()
            && self
                .layout
                .is_some_and(|(origin, _)| (origin.x - px(GUTTER)..origin.x).contains(&position.x))
    }

    /// The gutter and its dots, each centred on its prompt row, from the
    /// last layout's row height. A press on a dot asks the root for its
    /// command menu.
    fn gutter(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut dots: Vec<AnyElement> = Vec::new();
        if let Some((_, cell)) = self.layout {
            for (n, dot) in self.shell_dots().into_iter().enumerate() {
                dots.push(gutter_dot(&self.pane_id, n, dot, cell.height, cx).into_any_element());
            }
        }
        div()
            .flex_none()
            .w(px(GUTTER))
            .h_full()
            .relative()
            .children(dots)
    }

    /// Where the gutter dot on viewport row `row` sits: the point its menu
    /// anchors from, four pixels right of its right edge and level with its
    /// top.
    fn dot_anchor(&self, row: usize) -> Option<Point<Pixels>> {
        let (origin, cell) = self.layout?;
        #[expect(clippy::cast_precision_loss, reason = "a viewport row is small")]
        let top = row as f32 * cell.height + (cell.height - DOT) / 2.0;
        Some(point(
            origin.x + px(DOT_LEFT + DOT + MENU_GAP - GUTTER),
            origin.y + px(top),
        ))
    }

    /// A left press on the gutter's dot `index`: the root opens its command
    /// menu, anchored to the dot.
    fn open_shell_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(at) = self
            .shell_dots()
            .get(index)
            .and_then(|dot| self.dot_anchor(dot.row))
        else {
            return;
        };
        cx.emit(PaneEvent::ShellDotMenu {
            pane_id: self.pane_id.clone(),
            index,
            at,
        });
    }

    /// The bytes the gutter menu's "Re-run command" types for `command`:
    /// the line as it is, or a multi-line command as a bracketed paste with
    /// its newlines kept. `None` when the command holds a carriage return,
    /// which would run it partway, or when a multi-line command cannot go:
    /// the terminal has bracketed paste off, or the command holds an escape
    /// that could end the paste early.
    #[must_use]
    pub fn rerun_bytes(&self, command: &str) -> Option<Vec<u8>> {
        rerun_bytes(command, self.term.bracketed_paste())
    }

    /// Types `command` at the pane's session without a newline, as the
    /// gutter menu's "Re-run command" does, and hands the pane the keyboard
    /// back. A multi-line command the terminal cannot take as a paste is
    /// not typed.
    pub(crate) fn rerun_command(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(bytes) = self.rerun_bytes(command) {
            self.note_input();
            self.send_input(&bytes, cx);
        }
        self.focus(window, cx);
        cx.notify();
    }

    /// The window position of the centre of cell (`col`, `row`), from the
    /// last layout.
    pub fn cell_center(&self, col: usize, row: usize) -> Option<Point<Pixels>> {
        let (origin, cell) = self.layout?;
        #[expect(clippy::cast_precision_loss, reason = "grid coordinates are small")]
        let (x, y) = (
            (col as f32 + 0.5) * cell.width,
            (row as f32 + 0.5) * cell.height,
        );
        Some(point(origin.x + px(x), origin.y + px(y)))
    }

    /// The top of the cursor's row in points from the pane's top, shown or
    /// hidden, as the last layout draws it: the padding, then a line per
    /// row above it.
    ///
    /// Returns:
    ///     The row's top, or `None` before the first layout.
    #[must_use]
    pub fn cursor_row_top(&self) -> Option<f32> {
        let (_, cell) = self.layout?;
        let (row, _) = self.term.snapshot().cursor_point?;
        #[expect(clippy::cast_precision_loss, reason = "grid coordinates are small")]
        let row = row as f32;
        Some(crate::PADDING + row * cell.height)
    }

    /// The bottom of the cursor's row in points from the pane's top, shown
    /// or hidden, as the last layout draws it: the row's top and one line.
    ///
    /// Returns:
    ///     The row's bottom, or `None` before the first layout.
    #[must_use]
    pub fn cursor_row_bottom(&self) -> Option<f32> {
        let (_, cell) = self.layout?;
        Some(self.cursor_row_top()? + cell.height)
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        self.focus.focus(window, cx);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// Sets the filter committed text passes through before it is typed,
    /// or clears it.
    ///
    /// Args:
    ///     filter: Returns the keystroke to press in place of the text, or
    ///         `None` to type the text; `None` types all text as it is.
    pub fn set_typed_filter(&mut self, filter: Option<TypedFilter>) {
        self.typed_filter = filter;
    }

    /// Whether this pane drives its session's PTY size: the focused pane
    /// showing it, else the first on screen. Taking over sends the size.
    pub fn set_drives_size(&mut self, drives: bool) {
        if self.size_gate.set_driving(drives) {
            self.send_resize_unless_stale(false);
        }
    }

    /// This client resized the pane (the window, a split divider, the sidebar
    /// dragged, folded or unfolded): the next size it measures that differs claims
    /// the session.
    pub fn mark_resized(&mut self) {
        self.size_gate.mark_resized();
    }

    /// The user bound this pane's session in this client (the unbound pill,
    /// Add to current tab, a drop on the pane or a tab pill): the next size
    /// the pane sends claims the session, so the PTY takes the new pane's
    /// size at once.
    pub fn claim_next_size(&mut self) {
        self.size_gate.mark_bound();
    }

    /// This pane's window gained focus: a pane that drives its session's
    /// size sends it now with `claim: true`, even when it is unchanged, and
    /// one not measured yet claims at its first measure. A pane that does
    /// not drive the size claims nothing.
    pub fn claim_for_focus(&mut self) {
        if !self.size_gate.driving {
            return;
        }
        self.size_gate.mark_focus();
        if self.size_gate.measured {
            self.send_resize_unless_stale(false);
        }
    }

    /// This pane's window lost focus: a focus claim the pane has not sent
    /// yet is dropped.
    pub fn drop_focus_claim(&mut self) {
        self.size_gate.drop_focus();
    }

    /// Whether this pane answers its session's terminal queries, from
    /// history and live output alike. The others drop their answers.
    pub fn set_answers_queries(&mut self, answers: bool) {
        self.answers_queries = answers;
    }

    /// Show `session` in a fresh terminal waiting for its scrollback, then
    /// size its PTY to this pane. The caller asks for the scrollback once
    /// for every pane showing the session, and names the request through
    /// [`Self::expect_scrollback`].
    pub fn attach(
        &mut self,
        session: &SessionSnapshot,
        agents: &[AgentDescriptor],
        cx: &mut Context<Self>,
    ) {
        let context = SessionContext::of(session, agents);
        // A stale terminal is kept until the reply, and the size goes out
        // with the load's end.
        if !self.stale {
            self.fresh_terminal(context.default_cursor_shape(), context.keeps_marks());
        }
        self.session = Some(context);
        self.base_dirs = open::base_dirs(session);
        self.attachment.attach(session.id.clone(), (self.now)());
        self.size_gate.drop_resized();
        if self.stale {
            self.claim_at_load |= self.size_gate.claims((self.now)());
        } else {
            self.send_resize(false);
        }
        self.schedule_load_tick(cx);
        cx.notify();
    }

    /// Starts over as an attach does, for the daemon's resync: a fresh
    /// terminal waiting for the scrollback reply in hand, so the pane shows
    /// what a fresh attach would. A stale terminal is kept: only the load
    /// starts over, and the reply replaces the terminal.
    fn reattach_for_resync(&mut self) {
        if !self.stale
            && let Some(context) = &self.session
        {
            let cursor = context.default_cursor_shape();
            let keep_marks = context.keeps_marks();
            self.fresh_terminal(cursor, keep_marks);
        }
        self.attachment.load = Some(ScrollbackLoad::start((self.now)()));
    }

    /// Starts over for a session whose gutter rule has flipped: a terminal
    /// built for the pane's new mode, which waits for a fresh scrollback
    /// load, as a resync's does, so the replay records the shell's marks or
    /// stops recording them from the start.
    pub(crate) fn rebuild_for_gutter_flip(&mut self, cx: &mut Context<Self>) {
        self.reattach_for_resync();
        self.schedule_load_tick(cx);
        cx.notify();
    }

    /// Replaces the terminal, dropping any selection or mouse gesture on the
    /// old one. A terminal built with `keep_marks` records the commands its
    /// shell marks; the pane's gutter rule decides it.
    fn fresh_terminal(&mut self, cursor: CursorShape, keep_marks: bool) {
        let size = self.term.size();
        self.term = if keep_marks {
            Terminal::with_shell_marks(size, cursor, self.now.clone())
        } else {
            Terminal::new(size, cursor)
        };
        self.term.set_palette(self.palette);
        self.content_changed();
        self.tracker = Tracker::default();
        self.last_motion = None;
        self.sync_timer = None;
        self.sync_deadline = None;
        // Nothing logged for the old terminal outlives it.
        self.pre_layout = PreLayoutLog::default();
    }

    /// The terminal's content may read differently now.
    fn content_changed(&mut self) {
        self.content_generation = self.content_generation.wrapping_add(1);
    }

    /// Takes in the Linear context of the pane's host; a changed one reads
    /// every link again, since its issue links may differ.
    pub(crate) fn set_issue_context(&mut self, context: IssueContext, cx: &mut Context<Self>) {
        if self.issues != context {
            self.issues = context;
            self.content_changed();
            cx.notify();
        }
    }

    /// Takes in whether a Ctrl+click on a log of the pane's host follows it
    /// in a tab, which the link tip says.
    pub(crate) fn set_follows_logs(&mut self, follows: bool, cx: &mut Context<Self>) {
        if self.follows_logs != follows {
            self.follows_logs = follows;
            cx.notify();
        }
    }

    /// A `LoadScrollback` for the attached session went out under
    /// `request_id`: only its reply is written.
    pub fn expect_scrollback(&mut self, request_id: &str) {
        if let Some(load) = self.attachment.load.as_mut() {
            load.expect_reply_to(request_id.to_owned());
        }
    }

    /// Arms a timer for the scrollback load's next timeout or retry, or
    /// disarms it when the load has none.
    fn schedule_load_tick(&mut self, cx: &mut Context<Self>) {
        let deadline = self
            .attachment
            .load
            .as_ref()
            .and_then(ScrollbackLoad::next_deadline);
        self.load_timer = deadline.map(|deadline| {
            let delay = deadline.saturating_duration_since((self.now)());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                // Fails only when the pane is gone, leaving nothing to load.
                this.update(cx, TerminalPane::tick_load).ok();
            })
        });
    }

    fn tick_load(&mut self, cx: &mut Context<Self>) {
        let Some(load) = self.attachment.load.as_mut() else {
            return;
        };
        let mut steps = load.tick((self.now)());
        if self.stale {
            // The retry lines would be written into the old grid.
            steps.retain(|step| !matches!(step, Step::Status(_)));
        }
        if self.run_load_steps(steps, cx) {
            self.emit_retry(cx);
        }
        self.schedule_load_tick(cx);
        cx.notify();
    }

    /// Runs the load's steps; returns whether a retry is due. The root
    /// sends it, once for every pane showing the session.
    fn run_load_steps(&mut self, steps: Vec<Step>, cx: &mut Context<Self>) -> bool {
        let mut retry = false;
        // The load's live output always comes after its history.
        let output_follows = steps
            .iter()
            .any(|step| matches!(step, Step::Live(bytes) if !bytes.is_empty()));
        for step in steps {
            match step {
                Step::Status(text) => {
                    self.note_pre_layout(text.as_bytes());
                    self.term.feed(text.as_bytes());
                    self.content_changed();
                    self.service_term(cx);
                }
                Step::Request => retry = true,
                Step::History(bytes) => self.feed_history(&bytes, output_follows, cx),
                Step::Live(bytes) => self.feed_live(&bytes, cx),
                Step::Resize => self.send_load_end_resize(),
            }
        }
        retry
    }

    /// Records what the terminal writes before the pane's first layout, so
    /// that layout replays it at the pane's own size.
    fn note_pre_layout(&mut self, bytes: &[u8]) {
        if self.layout.is_none() {
            self.pre_layout.record(bytes);
        }
    }

    fn emit_retry(&self, cx: &mut Context<Self>) {
        let (Some(session_id), Some(load)) = (
            self.attachment.session_id.clone(),
            self.attachment.load.as_ref(),
        ) else {
            return;
        };
        if let LoadState::Loading(attempt) = load.state() {
            cx.emit(PaneEvent::ScrollbackRetry {
                session_id,
                attempt,
                request_id: load.request_id().map(str::to_owned),
            });
        }
    }

    /// Take in a newer snapshot of the attached session (its status).
    /// Returns whether the pane's gutter rule flipped, so the caller starts
    /// it over in the new mode.
    pub fn update_session(
        &mut self,
        session: &SessionSnapshot,
        agents: &[AgentDescriptor],
    ) -> bool {
        if self.session_id() != Some(session.id.as_str()) {
            return false;
        }
        let before = self.has_gutter();
        self.session = Some(SessionContext::of(session, agents));
        self.base_dirs = open::base_dirs(session);
        self.drop_marked_unless_accepting();
        before != self.has_gutter()
    }

    /// Take in a full session list: the attached session's entry, if listed.
    /// Returns whether the pane's gutter rule flipped, as
    /// [`Self::update_session`] does.
    pub fn refresh_sessions(
        &mut self,
        sessions: &[SessionSnapshot],
        agents: &[AgentDescriptor],
    ) -> bool {
        let Some(session) = self
            .session_id()
            .and_then(|id| sessions.iter().find(|session| session.id == id))
        else {
            return false;
        };
        let before = self.has_gutter();
        self.session = Some(SessionContext::of(session, agents));
        self.base_dirs = open::base_dirs(session);
        self.drop_marked_unless_accepting();
        before != self.has_gutter()
    }

    /// Forget the attached session. The caller sends `Detach` once no pane
    /// shows it.
    pub fn release(&mut self) {
        self.attachment.take();
        self.fresh_terminal(CursorShape::Block, false);
        self.stale = false;
        self.claim_at_load = false;
        self.session = None;
        self.base_dirs.clear();
        self.marked = None;
        self.load_timer = None;
        self.sync_timer = None;
        self.sync_deadline = None;
        self.size_gate.forget_input();
        self.size_gate.drop_resized();
        self.size_gate.drop_bound();
        self.size_gate.drop_focus();
    }

    /// Forget the attachment for a new connection, which starts unattached.
    /// The pane's recent input is kept, so a reconnecting typist still
    /// claims the size, and so is a focus claim not sent yet, so a pane
    /// whose window gained focus claims once its host lists it.
    ///
    /// The terminal is kept, and marked stale, until the new connection's
    /// scrollback reply replaces it (see [`Self::is_stale`]).
    pub fn reset_for_reconnect(&mut self) {
        if self.attachment.take().is_some() {
            self.stale = true;
        }
        self.stale_gutter = self.has_gutter();
        self.session = None;
        self.base_dirs.clear();
        self.marked = None;
        self.load_timer = None;
        self.sync_timer = None;
        self.sync_deadline = None;
        self.size_gate.reset_for_reconnect();
    }

    /// Whether the terminal still shows a dropped connection's grid, kept
    /// until the new connection's scrollback reply replaces it.
    #[must_use]
    pub fn is_stale(&self) -> bool {
        self.stale
    }

    /// Whether the attached session takes input; a composition is only
    /// held while it does.
    fn accepts_input(&self) -> bool {
        self.session.is_some_and(SessionContext::accepts_input)
    }

    /// The document the platform sees, in UTF-16 units: the composition the
    /// pane holds, or the phantom document's one unit.
    fn document_len(&self) -> usize {
        self.marked.as_deref().map_or(phantom_len(), utf16_len)
    }

    fn drop_marked_unless_accepting(&mut self) {
        if !self.accepts_input() {
            self.marked = None;
        }
    }

    /// Drops the composition in progress without sending it.
    fn drop_marked(&mut self, cx: &mut Context<Self>) {
        if self.marked.take().is_some() {
            cx.notify();
        }
    }

    /// A scrollback reply: the history, then any output held back while it
    /// loaded unless the daemon restarted the forwarder for it. Ignored,
    /// and not decoded, unless it is the first reply since the attach and
    /// answers the latest request.
    ///
    /// A reply without a request id is the daemon's resync of a session whose
    /// output outran this connection: dropped while the pane's own load is
    /// pending (that request's reply supersedes it), and otherwise written to
    /// a fresh terminal exactly as an attach's reply is.
    pub fn on_scrollback(
        &mut self,
        reply: &ScrollbackReply,
        cx: &mut Context<Self>,
    ) -> Result<(), base64::DecodeError> {
        let Some(state) = self.attachment.load.as_ref().map(ScrollbackLoad::state) else {
            return Ok(());
        };
        let mut resync_history = None;
        if reply.request_id.is_none() {
            if matches!(state, LoadState::Loading(_)) {
                tracing::debug!(
                    "dropping a resync of session {:?} while its own load is pending",
                    reply.session_id
                );
                return Ok(());
            }
            // Decoded before the pane starts over, so a resync that does not
            // decode leaves the pane as it was.
            match B64.decode(&reply.data_b64) {
                Ok(history) => resync_history = Some(history),
                Err(err) => {
                    tracing::warn!(
                        ?err,
                        "keeping the pane of session {:?}: its resync did not decode",
                        reply.session_id
                    );
                    return Ok(());
                }
            }
            self.reattach_for_resync();
        }
        let Some(load) = self.attachment.load.as_mut() else {
            return Ok(());
        };
        let verdict = load.on_reply(
            reply.request_id.as_deref(),
            reply.forwarder_restarted,
            reply.truncated,
            || match resync_history {
                Some(history) => Ok(history),
                None => B64.decode(&reply.data_b64),
            },
        )?;
        match verdict {
            ReplyVerdict::Accepted(steps) => self.accept_load(steps, cx),
            ReplyVerdict::Stale => tracing::debug!(
                "dropping a scrollback reply for session {:?} to an earlier request {:?}",
                reply.session_id,
                reply.request_id
            ),
            ReplyVerdict::NotLoading => {}
        }
        Ok(())
    }

    /// Writes an accepted scrollback reply's steps. A stale terminal is
    /// replaced first, so the old grid is drawn until the replay is written
    /// in one go.
    fn accept_load(&mut self, steps: Vec<Step>, cx: &mut Context<Self>) {
        self.load_timer = None;
        if self.stale {
            let (cursor, keep_marks) = self
                .session
                .as_ref()
                .map_or((CursorShape::Block, false), |context| {
                    (context.default_cursor_shape(), context.keeps_marks())
                });
            self.fresh_terminal(cursor, keep_marks);
        }
        self.run_load_steps(steps, cx);
        self.stale = false;
    }

    pub fn on_pty_output(
        &mut self,
        data_b64: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), base64::DecodeError> {
        let bytes = B64.decode(data_b64)?;
        let live = self
            .attachment
            .load
            .as_mut()
            .and_then(|load| load.on_output(bytes));
        if let Some(bytes) = live {
            self.feed_live(&bytes, cx);
        }
        Ok(())
    }

    /// Feeds replayed history. A cursor-position query at its very end is
    /// still waiting for its answer, so it is answered as live output is,
    /// unless `output_follows`: output after it means another client has
    /// answered it already. Every earlier query was answered when it was
    /// first made.
    ///
    /// The tracer answers and removes `ConPTY`'s startup query, so this path
    /// serves sessions on older tracers, where `ConPTY` writes nothing until a
    /// client answers it.
    ///
    /// Known limit: the query is answered a second time when another client
    /// already answered it and the child has printed nothing since, or when
    /// the program got its answer and now waits in silence.
    fn feed_history(&mut self, bytes: &[u8], output_follows: bool, cx: &mut Context<Self>) {
        self.content_changed();
        match bytes.strip_suffix(CURSOR_POSITION_QUERY) {
            Some(answered) if !output_follows => {
                self.note_pre_layout(answered);
                self.term.feed_history(answered);
                self.feed_live(CURSOR_POSITION_QUERY, cx);
            }
            _ => {
                self.note_pre_layout(bytes);
                self.term.feed_history(bytes);
                self.service_term(cx);
            }
        }
    }

    /// Feeds live output and answers what it asks for when this pane
    /// answers for its session.
    fn feed_live(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.note_pre_layout(bytes);
        self.term.feed(bytes);
        self.content_changed();
        self.service_term(cx);
    }

    /// Answers what the terminal asked for while it advanced: the replies it
    /// queues for the child and the texts the program stored on the clipboard
    /// (OSC 52), both only from the pane that answers for the session, and
    /// then the check for a synchronized update still pending.
    fn service_term(&mut self, cx: &mut Context<Self>) {
        let replies = self.term.take_replies();
        if self.answers_queries && !replies.is_empty() {
            self.send_to_child(&replies, true);
        }
        let copies = self.term.take_copies();
        if self.answers_queries {
            for text in copies {
                cx.emit(PaneEvent::Copied { text });
            }
        }
        self.track_sync(cx);
    }

    /// Follows the terminal's synchronized update (`DEC 2026`): records the
    /// pane's own deadline for one that has just become pending, drops it
    /// when none is, and arms the timer for it — only when the deadline
    /// moved, so a chunk of output does not restart an armed timer.
    fn track_sync(&mut self, cx: &mut Context<Self>) {
        let deadline = if self.term.sync_pending() {
            match self.sync_deadline {
                Some(deadline) => Some(deadline),
                // vte times the update on a real clock, which the injected
                // one cannot move, so the pane keeps its own.
                None => Some((self.now)() + SYNC_TIMEOUT),
            }
        } else {
            None
        };
        if deadline != self.sync_deadline {
            self.sync_deadline = deadline;
            self.arm_sync_tick(cx);
        }
    }

    /// Arms the timer that wakes the pane at the pending synchronized
    /// update's deadline, or disarms it when none is pending.
    fn arm_sync_tick(&mut self, cx: &mut Context<Self>) {
        self.sync_timer = self.sync_deadline.map(|deadline| {
            let delay = deadline.saturating_duration_since((self.now)());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                // Fails only when the pane is gone, and its terminal with it.
                this.update(cx, TerminalPane::tick_sync).ok();
            })
        });
    }

    /// The timer fired: end the synchronized update whose deadline has
    /// passed, writing what it buffered to the grid. One the timer ran ahead
    /// of waits for its deadline again.
    fn tick_sync(&mut self, cx: &mut Context<Self>) {
        let Some(deadline) = self.sync_deadline else {
            return;
        };
        if deadline <= (self.now)() {
            self.term.stop_sync();
            self.service_term(cx);
            cx.notify();
        } else {
            self.arm_sync_tick(cx);
        }
    }

    fn send(&self, msg: ClientMessage) {
        self.tx.send(NetCommand::Send(Box::new(msg)));
    }

    /// Sends what the user typed or pasted, and scrolls to the live screen.
    /// While the pane's host is not connected nothing is sent and nothing
    /// scrolls: the root is told, so it can say why. Returns the session it
    /// went to, or `None` when it sent nothing.
    fn send_input(&mut self, bytes: &[u8], cx: &mut Context<Self>) -> Option<String> {
        if !self.tx.accepting() {
            if self.attachment.session_id.is_some() && self.accepts_input() {
                cx.emit(PaneEvent::InputNotSent);
            }
            return None;
        }
        let sent_to = self.send_to_child(bytes, false);
        if sent_to.is_some() {
            self.term.scroll_to_bottom();
        }
        sent_to
    }

    /// Sends `bytes` as input unless nothing is attached or the session has
    /// stopped, flagged `automatic` for bytes the terminal sent on its own.
    /// Returns the session it sent to, or `None` when it sent nothing.
    fn send_to_child(&self, bytes: &[u8], automatic: bool) -> Option<String> {
        let session_id = self.attachment.session_id.clone()?;
        if !self.session.is_some_and(SessionContext::accepts_input) {
            return None;
        }
        self.send(ClientMessage::SendInput {
            session_id: session_id.clone(),
            data_b64: B64.encode(bytes),
            automatic,
        });
        Some(session_id)
    }

    /// Sends the terminal's size when the size gate allows, claimed when
    /// `resized` (a shown pane's measured size changed), the pane had recent
    /// input, the user bound its session in this client, or its window
    /// gained focus.
    fn send_resize(&mut self, resized: bool) {
        if !self.size_gate.allows() {
            return;
        }
        let Some(session_id) = self.attachment.session_id.clone() else {
            return;
        };
        let GridSize { cols, rows } = self.term.size();
        let (Ok(cols), Ok(rows)) = (u16::try_from(cols), u16::try_from(rows)) else {
            return;
        };
        let bound = self.size_gate.take_bound();
        let focus = self.size_gate.take_focus();
        self.send(ClientMessage::Resize {
            session_id,
            cols,
            rows,
            claim: resized || self.size_gate.claims((self.now)()) || bound || focus,
        });
    }

    /// Sends the size as [`Self::send_resize`] does, unless the terminal is
    /// stale: then the scrollback load's end sends the one size, so nothing
    /// sent meanwhile takes a claim that size carries.
    /// A held size that would have claimed (a measure this client resized,
    /// or recent input, on a pane that drives the size) marks the load's
    /// end to claim; a focus gain or a bind waits in the size gate.
    fn send_resize_unless_stale(&mut self, resized: bool) {
        if !self.stale {
            self.send_resize(resized);
            return;
        }
        let claims = resized || self.size_gate.claims((self.now)());
        self.claim_at_load |= self.size_gate.allows() && claims;
    }

    /// The scrollback load's end sends the size, claimed when a size held
    /// while the terminal was stale would have claimed. The held claim is
    /// taken whether or not the size goes out.
    fn send_load_end_resize(&mut self) {
        let claim = std::mem::take(&mut self.claim_at_load);
        self.send_resize(claim);
    }

    /// The pane had keyboard or pointer input: the first after an idle
    /// spell sends the size again, claimed, ahead of the input itself.
    fn note_input(&mut self) {
        if self.size_gate.note_input((self.now)()) {
            self.send_resize_unless_stale(false);
        }
    }

    /// Sizes the terminal to `size`, telling the session when the size gate
    /// allows. Returns whether the terminal was resized.
    fn ensure_size(&mut self, size: GridSize) -> bool {
        let changed = size != self.term.size();
        if changed {
            self.term.resize(size);
            self.content_changed();
        }
        if let Some(resized) = self.size_gate.measure(changed) {
            self.send_resize_unless_stale(resized);
        }
        changed
    }

    /// Lays the terminal out at `bounds`: sizes it, replays what it wrote
    /// before the layout at the pane's own size, and returns whether the
    /// gutter must be rebuilt.
    fn lay_out(&mut self, bounds: Bounds<Pixels>, m: &Metrics) -> bool {
        let resized = self.ensure_size(grid_size(bounds, m));
        let cell = cell_size(m);
        let relaid = resized || self.layout.is_none_or(|(_, old)| old != cell);
        self.layout = Some((bounds.origin, cell));
        let replayed = self.replay_pre_layout();
        relaid || replayed
    }

    /// Rebuilds the terminal at the pane's own size by replaying what it wrote
    /// before the first layout, at that size; a replay drops the replies and
    /// copies it would queue, and sends nothing. Returns whether it replayed.
    fn replay_pre_layout(&mut self) -> bool {
        let Some(payloads) = self.pre_layout.take() else {
            return false;
        };
        let Some(context) = &self.session else {
            return false;
        };
        let cursor = context.default_cursor_shape();
        let keep_marks = context.keeps_marks();
        self.fresh_terminal(cursor, keep_marks);
        for payload in payloads {
            self.term.feed_history(&payload);
        }
        self.content_changed();
        true
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session else {
            return;
        };
        // A key the pane leaves alone goes on to the input handler, which
        // types it.
        if !self.run_key(&event.keystroke, session, cx) {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Presses `keystroke` on the pane as its own keyboard would: the bytes
    /// [`term_input::key_action`] decides for the session's modes (an
    /// application-cursor arrow included), a copy, a paste, or nothing.
    pub fn press(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let Some(session) = self.session else {
            return;
        };
        self.run_key(keystroke, session, cx);
        cx.notify();
    }

    /// Runs `keystroke` through the pane's key handling: a pending dead key
    /// ends first, then the action sends, copies, pastes or does nothing.
    /// Returns whether the terminal handled it; a key it leaves alone is
    /// typed text for the input handler.
    fn run_key(&mut self, ks: &Keystroke, session: SessionContext, cx: &mut Context<Self>) -> bool {
        self.note_input();
        let action = term_input::key_action(
            ks,
            self.term.app_cursor(),
            self.term.has_selection(),
            session.shift_enter,
            term_input::CopyKeys::current(),
        );
        let Some(action) = action else {
            self.last_key_char = ks.key_char.clone().filter(|text| text.chars().count() == 1);
            return false;
        };
        self.last_key_char = None;
        if self.end_dead_key(ks, cx) {
            match action {
                KeyAction::Send(bytes) => {
                    self.term.clear_selection();
                    self.send_input(&bytes, cx);
                }
                KeyAction::Copy { clear_selection } => self.copy_selection(clear_selection, cx),
                KeyAction::Paste => self.paste(cx),
                KeyAction::Consume => {}
            }
        }
        true
    }

    /// Ends a pending dead key when the terminal handles `ks` itself: the
    /// accent is cancelled by Backspace, dropped for Escape and sent ahead
    /// of any other key. Returns whether `ks` still does its own action.
    fn end_dead_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(accent) = self.take_dead_key() else {
            return true;
        };
        match term_input::dead_key_fate(ks) {
            DeadKeyFate::Cancel => false,
            DeadKeyFate::Drop => true,
            DeadKeyFate::SendFirst => {
                self.send_input(accent.as_bytes(), cx);
                true
            }
            DeadKeyFate::SendInstead => {
                self.send_input(accent.as_bytes(), cx);
                false
            }
        }
    }

    /// Takes the pending dead key's accent, clearing the key Windows still
    /// holds. Returns `None` when no accent is pending.
    fn take_dead_key(&mut self) -> Option<String> {
        if !self.dead_key {
            return None;
        }
        let accent = self.marked.take()?;
        flush_dead_key();
        Some(accent)
    }

    fn copy_selection(&mut self, clear_selection: bool, cx: &mut Context<Self>) {
        if let Some(text) = self.term.selection_text() {
            cx.emit(PaneEvent::Copied { text });
        }
        if clear_selection {
            self.term.clear_selection();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let item = crate::clipboard::read(cx);
        let text = item.as_ref().and_then(ClipboardItem::text);
        let pasted = text.as_deref().filter(|text| !text.is_empty());
        if pasted.is_none() && self.remote && self.session.is_some_and(|s| s.agent_up) {
            self.note_input();
            // The agent would read its own host's clipboard, not this one's,
            // so an image goes up to that host as a file. A remote shell
            // still gets `^V`.
            if let Some(session_id) = self.attachment.session_id.clone()
                && let Some((name, bytes)) = pasted_image(item.as_ref(), cx)
            {
                cx.emit(PaneEvent::PasteImage {
                    session_id,
                    name,
                    bytes,
                });
            }
            return;
        }
        if let Some(text) = pasted {
            if let Some(session_id) = self.attachment.session_id.clone() {
                self.paste_text(text, &session_id, cx);
            }
            return;
        }
        // A clipboard with no text sends the agent's image-paste key and
        // logs nothing, since nothing was pasted.
        self.note_input();
        let image_paste = self
            .session
            .map_or(ImagePaste::CtrlV, |session| session.image_paste);
        let bytes = term_input::paste_input(None, self.term.bracketed_paste(), image_paste);
        self.send_input(&bytes, cx);
    }

    /// Types `bytes` into the session as typed input, as a key's bytes go:
    /// a pending dead key's accent sends first, then the size is claimed and
    /// the pane repaints at the live screen.
    pub fn type_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if bytes.is_empty() {
            return;
        }
        self.note_input();
        self.term.clear_selection();
        if let Some(accent) = self.take_dead_key() {
            self.send_input(accent.as_bytes(), cx);
        }
        self.send_input(bytes, cx);
        cx.notify();
    }

    /// Pastes `text` into the session, bracketed when the program asked,
    /// while the pane still shows `session_id`.
    pub fn paste_text(&mut self, text: &str, session_id: &str, cx: &mut Context<Self>) {
        if self.attachment.session_id.as_deref() != Some(session_id) {
            tracing::debug!(%session_id, "a paste for a session the pane no longer shows");
            return;
        }
        self.note_input();
        let bracketed = self.term.bracketed_paste();
        let bytes = term_input::paste_bytes(text, bracketed);
        // A paste no session took is not logged: nothing saw it.
        if let Some(session_id) = self.send_input(&bytes, cx) {
            tracing::info!(
                "{}",
                paste_log_line(
                    next_paste_number(),
                    &session_id,
                    text.chars().count(),
                    bracketed,
                    bytes.len(),
                )
            );
        }
        cx.notify();
    }

    /// The size of the pane's grid at `line_height` a row: what a wheel set
    /// to scroll one screen at a time moves by.
    fn grid_extent(&self, line_height: Pixels) -> Size<Pixels> {
        let grid = self.term.size();
        let cell_width = self
            .layout
            .map_or(px(self.font.size), |(_, cell)| px(cell.width));
        size(cell_width * grid.cols, line_height * grid.rows)
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.note_input();
        let line_height = self
            .layout
            .map_or(px(self.font.size * 1.2), |(_, cell)| px(cell.height));
        let page = self.grid_extent(line_height);
        self.scroll_accum += event.delta.pixel_delta(line_height, page).y / line_height;
        let lines = self.scroll_accum.trunc();
        if lines != 0.0 {
            self.scroll_accum -= lines;
            // Saturating cast: a single wheel event never scrolls i32::MAX lines.
            #[expect(
                clippy::cast_possible_truncation,
                reason = "whole-line count from a wheel delta"
            )]
            self.wheel(lines as i32, event.position, event.modifiers);
            cx.notify();
        }
    }

    /// Scrolls `lines` (positive is up): as wheel reports when the child
    /// asked for the mouse, as arrow keys on an alternate screen that asked
    /// for them, and through the history otherwise.
    fn wheel(&mut self, lines: i32, position: Point<Pixels>, modifiers: Modifiers) {
        let mode = self.term.mode();
        if mouse::reports(mode, modifiers.shift) {
            let button = if lines > 0 {
                mouse::Button::WheelUp
            } else {
                mouse::Button::WheelDown
            };
            for _ in 0..lines.unsigned_abs() {
                self.report(button, mouse::ReportKind::Press, modifiers, position, true);
            }
        } else if mouse::wheel_sends_arrows(mode) {
            self.send_to_child(&mouse::wheel_arrows(lines, self.term.app_cursor()), true);
        } else {
            self.term.scroll(lines);
        }
    }

    fn cell_at(&self, position: Point<Pixels>) -> Option<ViewportCell> {
        let (x, y, cell) = self.grid_offset(position)?;
        Some(ViewportCell::at(x, y, cell, self.term.size()))
    }

    /// `position` in pixels from the grid's top-left corner, with the cell
    /// size, as last laid out.
    fn grid_offset(&self, position: Point<Pixels>) -> Option<(f32, f32, CellSize)> {
        let (origin, cell) = self.layout?;
        let x = (position.x - origin.x) / px(1.0);
        let y = (position.y - origin.y) / px(1.0);
        Some((x, y, cell))
    }

    /// Sends the report of the pointer at `position`, flagged `automatic`
    /// for a report the terminal produced on its own — a wheel report or a
    /// motion report — rather than one the owner clicked.
    fn report(
        &self,
        button: mouse::Button,
        kind: mouse::ReportKind,
        modifiers: Modifiers,
        position: Point<Pixels>,
        automatic: bool,
    ) {
        let Some((x, y, cell)) = self.grid_offset(position) else {
            return;
        };
        let size = self.term.size();
        let report = mouse::Report {
            button,
            kind,
            mods: mouse::Mods {
                shift: modifiers.shift,
                alt: modifiers.alt,
                ctrl: modifiers.control,
            },
            cell: ViewportCell::at(x, y, cell, size),
            pixel: mouse::PixelPos::at(x, y, cell, size),
        };
        let encoding = mouse::Encoding::of(self.term.mode(), self.term.mouse_ext());
        self.send_to_child(&mouse::encode(&report, encoding), automatic);
    }

    /// Whether `event`, a press with no gesture in progress, would be reported
    /// to the program. Shift+right-click is the way to a program's own right
    /// button, so it is reported whatever Shift would do on another button.
    fn press_would_report(&self, event: &MouseDownEvent) -> bool {
        let shift = event.modifiers.shift && event.button != MouseButton::Right;
        self.tracker.idle() && mouse::reports(self.term.mode(), shift)
    }

    /// Records whether the press now being handled began on a pane that is
    /// not the tab's focused one.
    pub(crate) fn note_press_on_inactive_pane(&mut self, inactive: bool) {
        self.inactive_pane_at_press = inactive;
    }

    /// Records whether the phone's on-screen keyboard is up over this
    /// terminal; a desktop pane's stays false.
    pub(crate) fn set_phone_keyboard_up(&mut self, up: bool) {
        self.phone_keyboard_up = up;
    }

    /// Whether the program asked for mouse reports, so a plain press is its
    /// click.
    pub(crate) fn reports_mouse(&self) -> bool {
        mouse::reports(self.term.mode(), false)
    }

    /// Makes this pane the phone's terminal: its links open on a tap with no
    /// modifier and are underlined at all times.
    pub(crate) fn set_phone_links(&mut self) {
        self.phone_links = true;
    }

    /// A left press on the phone's terminal that lands on a link: it waits
    /// for its release to open the link, and goes no further, so the
    /// keyboard is left as it is and no selection starts. Returns whether
    /// it did.
    fn phone_link_press(&mut self, event: &MouseDownEvent) -> bool {
        if !self.phone_links || event.button != MouseButton::Left || event.first_mouse {
            return false;
        }
        let Some(cell) = self.cell_within(event.position) else {
            return false;
        };
        let Some(link) = self.link_at(cell.row, cell.col) else {
            return false;
        };
        self.phone_tap = Some(((cell.row, cell.col), link));
        true
    }

    /// The release of a phone press on a link: on the cell it began on, a
    /// tap, which raises an issue link's card and opens any other link;
    /// anywhere else nothing. Returns whether a press on a link was waiting
    /// for it.
    fn phone_link_release(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) -> bool {
        if event.button != MouseButton::Left {
            return false;
        }
        let Some((at, link)) = self.phone_tap.take() else {
            return false;
        };
        let tapped = self
            .cell_within(event.position)
            .is_some_and(|cell| (cell.row, cell.col) == at);
        if !tapped {
            return true;
        }
        match issue_identifier(&link) {
            Some(identifier) => self.hold_phone_card(link, identifier, cx),
            None => cx.emit(PaneEvent::OpenLink {
                link,
                base_dirs: self.base_dirs.clone(),
                session: self.session_id().map(str::to_owned),
                action: LinkAction::Viewer,
                at: event.position,
            }),
        }
        true
    }

    /// A phone tap on issue link `link`, issue `identifier`: asks for the
    /// issue and holds its card, which the root fills and the phone draws;
    /// the pane draws no card of its own there.
    fn hold_phone_card(&mut self, link: TerminalLink, identifier: String, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::AskLinearIssue {
            identifier: identifier.clone(),
        });
        let web_url = link.target.clone();
        self.card.shown = Some(ShownCard {
            link,
            by_ctrl: false,
            at: Point::default(),
            read_at: self.card_key(),
        });
        self.card.model = None;
        cx.emit(PaneEvent::ShowLinearCard {
            identifier,
            web_url,
        });
        cx.notify();
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        self.note_input();
        let inactive_pane = std::mem::take(&mut self.inactive_pane_at_press);
        // The gutter is the dots' own: a press there starts no selection
        // and reaches no program.
        if self.in_gutter(event.position) {
            self.gutter_press(event, window);
            cx.stop_propagation();
            return;
        }
        // On the phone a tap on a link opens it on its release, whatever
        // the keyboard is doing.
        if self.phone_link_press(event) {
            cx.notify();
            return;
        }
        // On the phone a tap toggles the soft keyboard. A first-mouse press
        // only brings the window forward, and a session that takes no input
        // has nothing to type into.
        if event.button == MouseButton::Left
            && !event.first_mouse
            && self.tap_toggles_keyboard(
                window,
                mouse::reports(self.term.mode(), event.modifiers.shift),
            )
        {
            return;
        }
        // A press on a link goes ahead of a selection, a paste or a mouse
        // report; its release then finds no gesture to end.
        if self.link_press(event, cx) {
            return;
        }
        // A right-click outside a gesture pastes this client's clipboard, as
        // Ctrl+V does: the program never sees the press, so a program on
        // another host cannot answer it from that host's clipboard. With no
        // text on the clipboard it sends nothing, not Ctrl+V's `^V`, which
        // such a program would answer the same way. A right-click that brings
        // the window forward does neither: it only focuses.
        if event.button == MouseButton::Right
            && !event.modifiers.shift
            && !event.first_mouse
            && self.tracker.idle()
        {
            let text = crate::clipboard::read(cx).and_then(|item| item.text());
            if text.is_some_and(|text| !text.is_empty()) {
                self.paste(cx);
            }
            cx.notify();
            return;
        }
        // The press that brings focus to a pane only focuses when
        // click-through is off, as the press that brings the window itself
        // forward always does, and a press on the tab's own pane while a
        // palette or menu holds the keyboard does too: under mouse reporting
        // it would otherwise reach the program, and a click meant to focus a
        // pane, bring the window forward or dismiss an overlay could answer a
        // question on screen.
        let swallow = event.first_mouse
            || (!self.focused_at_press && (!ClickThrough::get(cx) || !inactive_pane));
        if swallow && self.press_would_report(event) {
            cx.notify();
            return;
        }
        // Shift+right-click is the way to a program's own right button: the
        // press is reported, without Shift, when the program asked for
        // mouse reports, and its release follows in `on_mouse_up`.
        if event.button == MouseButton::Right
            && event.modifiers.shift
            && self.tracker.idle()
            && mouse::reports(self.term.mode(), false)
            && self.cell_at(event.position).is_some()
        {
            if self
                .tracker
                .down(mouse::Button::Right, self.term.mode(), false)
                == Some(Gesture::Report)
            {
                self.report(
                    mouse::Button::Right,
                    mouse::ReportKind::Press,
                    without_shift(event.modifiers),
                    event.position,
                    false,
                );
            }
            cx.notify();
            return;
        }
        let (Some(cell), Some(button)) =
            (self.cell_at(event.position), report_button(event.button))
        else {
            return;
        };
        match self
            .tracker
            .down(button, self.term.mode(), event.modifiers.shift)
        {
            Some(Gesture::Report) => {
                self.report(
                    button,
                    mouse::ReportKind::Press,
                    event.modifiers,
                    event.position,
                    false,
                );
            }
            Some(Gesture::Select) => {
                let point = cell.to_point(self.term.display_offset());
                let ty = mouse::selection_type(event.click_count);
                self.term.start_selection(ty, point, cell.side);
            }
            None => return,
        }
        cx.notify();
    }

    /// A Ctrl+click on a URL or a path opens it, and a Ctrl+Shift+click or a
    /// Ctrl+right-click on a path opens the link menu; inside a selection the
    /// selected text is the path. Only the first press of a multi-click acts;
    /// the later ones do nothing. Returns whether `event` was such a press,
    /// which goes no further.
    fn link_press(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        // Ctrl+Shift+right-click stays the program's own right button.
        let takes = match event.button {
            MouseButton::Left => true,
            MouseButton::Right => !event.first_mouse && !event.modifiers.shift && !self.phone_links,
            _ => false,
        };
        if !takes || !event.modifiers.secondary(cx) {
            return false;
        }
        let Some(link) = self
            .cell_within(event.position)
            .and_then(|cell| self.link_under(cell.row, cell.col))
        else {
            return false;
        };
        if event.click_count == 1 {
            cx.emit(self.link_click(link, event));
        }
        cx.notify();
        true
    }

    /// A press in the gutter, which the dots own: it starts no selection
    /// and reaches no program. A press beside a dot is still a tap on the
    /// terminal, so on the phone it toggles the keyboard as one.
    fn gutter_press(&self, event: &MouseDownEvent, window: &mut Window) {
        if event.button == MouseButton::Left && !event.first_mouse {
            self.tap_toggles_keyboard(window, false);
        }
    }

    /// On the phone, a tap toggles the soft keyboard: while it is up, the
    /// tap puts it away and goes no further, so nothing reaches the program
    /// and no selection starts; while it is down, the tap raises it as a
    /// text field does, unless `program_takes_the_tap`, when the tap is the
    /// program's own click, or the session takes no input. Returns whether
    /// it lowered the keyboard.
    fn tap_toggles_keyboard(&self, window: &mut Window, program_takes_the_tap: bool) -> bool {
        if self.phone_keyboard_up {
            crate::keyboard::lower(window);
            return true;
        }
        if self.accepts_input() && !program_takes_the_tap {
            crate::keyboard::raise(window);
        }
        false
    }

    /// A move over the pane with no button down: a hover report when the
    /// child asked for all motion. Moves during a gesture go through
    /// [`Self::on_gesture_move`].
    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>) {
        if self.size_gate.note_pointer(event.position, (self.now)()) {
            self.send_resize_unless_stale(false);
        }
        let mode = self.term.mode();
        if self.tracker.moving().is_some()
            || !mouse::reports(mode, event.modifiers.shift)
            || !mouse::reports_motion(mode, false)
            || self.in_gutter(event.position)
        {
            return;
        }
        if let Some(cell) = self.cell_at(event.position) {
            self.report_motion(mouse::Button::None, event.modifiers, cell, event.position);
        }
    }

    /// A move anywhere in the window during a gesture, clamped to the grid:
    /// a drag report, or the selection extends.
    fn on_gesture_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (Some(gesture), Some(cell)) = (self.tracker.moving(), self.cell_at(event.position))
        else {
            return;
        };
        match gesture {
            Gesture::Report => {
                if mouse::reports_motion(self.term.mode(), true) {
                    let button = self.tracker.held().unwrap_or(mouse::Button::None);
                    self.report_motion(button, event.modifiers, cell, event.position);
                }
            }
            Gesture::Select => {
                let point = cell.to_point(self.term.display_offset());
                self.term.update_selection(point, cell.side);
                cx.notify();
            }
        }
    }

    /// A move anywhere in the window: the cell under the mouse while it is
    /// over this pane's grid (`over`), and whether Ctrl is held.
    fn on_hover_move(&mut self, event: &MouseMoveEvent, over: bool, cx: &mut Context<Self>) {
        let cell = over
            .then(|| self.cell_within(event.position))
            .flatten()
            .map(|cell| (cell.row, cell.col));
        let active = event.modifiers.secondary(cx);
        let changed = (active, cell) != (self.links.active, self.links.cell);
        let shown = active || self.links.active;
        self.links.active = active;
        self.links.cell = cell;
        if changed && shown {
            cx.notify();
        }
        if changed {
            self.check_spaced(cx);
            self.follow_card(cx);
        }
    }

    /// The issue link under the pointer, Ctrl held or not.
    fn issue_under_mouse(&self) -> Option<TerminalLink> {
        let (row, col) = self.links.cell?;
        self.link_at(row, col)
            .filter(|link| link.kind == LinkKind::Issue)
    }

    /// The pointer or Ctrl changed: the card follows the issue link under
    /// the pointer.
    fn follow_card(&mut self, cx: &mut Context<Self>) {
        // The phone has no pointer to rest: a tap raises its card.
        if self.phone_links {
            return;
        }
        self.rebase_card();
        let under = self.issue_under_mouse();
        if under != self.card.under {
            self.enter_issue(under, cx);
        }
        self.card_on_ctrl(cx);
    }

    /// The pointer moved onto issue link `under`, or off one (`None`): asks
    /// for the new one and arms its rest timer; the card settles once every
    /// listener of the move ran, so a move onto the card keeps it.
    fn enter_issue(&mut self, under: Option<TerminalLink>, cx: &mut Context<Self>) {
        self.card.timer = None;
        self.card.deadline = None;
        if let Some(link) = &under {
            if let Some(identifier) = issue_identifier(link) {
                cx.emit(PaneEvent::AskLinearIssue { identifier });
            }
            let shown = self
                .card
                .shown
                .as_ref()
                .is_some_and(|shown| shown.link == *link);
            if !shown {
                self.card.deadline = Some((self.now)() + CARD_REST);
                self.arm_card_tick(cx);
            }
        }
        self.card.under = under;
        Self::settle_card_later(cx);
    }

    /// Ctrl held over an issue link shows its card at once; releasing it
    /// hides a card only Ctrl showed.
    fn card_on_ctrl(&mut self, cx: &mut Context<Self>) {
        self.rebase_card();
        if !self.links.active {
            if self.card.shown.as_ref().is_some_and(|shown| shown.by_ctrl) {
                self.hide_card(cx);
            }
            return;
        }
        let Some(link) = self.card.under.clone() else {
            return;
        };
        if self
            .card
            .shown
            .as_ref()
            .is_none_or(|shown| shown.link != link)
        {
            self.show_card(link, true, cx);
        }
    }

    /// Arms the timer that wakes the pane when the rest on the hovered issue
    /// link is long enough, or disarms it when no rest is timed.
    fn arm_card_tick(&mut self, cx: &mut Context<Self>) {
        self.card.timer = self.card.deadline.map(|deadline| {
            let delay = deadline.saturating_duration_since((self.now)());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                // Fails only when the pane is gone, and its card with it.
                this.update(cx, TerminalPane::tick_card).ok();
            })
        });
    }

    /// The rest timer fired: shows the card of the link still under the
    /// pointer once its rest is long enough. One the timer ran ahead of
    /// waits for its deadline again.
    fn tick_card(&mut self, cx: &mut Context<Self>) {
        let Some(deadline) = self.card.deadline else {
            return;
        };
        if deadline > (self.now)() {
            self.arm_card_tick(cx);
            return;
        }
        self.card.deadline = None;
        self.rebase_card();
        let Some(link) = self.card.under.clone() else {
            return;
        };
        if self.issue_under_mouse().as_ref() != Some(&link) {
            // New output moved the link under a pointer that stood still.
            self.follow_card(cx);
            return;
        }
        match self.card.shown.as_mut() {
            Some(shown) if shown.link == link => shown.by_ctrl = false,
            _ => self.show_card(link, false, cx),
        }
    }

    /// Shows the card of `link` below the hovered row; `by_ctrl` when only
    /// Ctrl showed it.
    fn show_card(&mut self, link: TerminalLink, by_ctrl: bool, cx: &mut Context<Self>) {
        let (Some(at), Some(identifier)) = (self.card_anchor(&link), issue_identifier(&link))
        else {
            return;
        };
        let web_url = link.target.clone();
        self.card.shown = Some(ShownCard {
            link,
            by_ctrl,
            at,
            read_at: self.card_key(),
        });
        self.card.model = None;
        cx.emit(PaneEvent::ShowLinearCard {
            identifier,
            web_url,
        });
        cx.notify();
    }

    /// Hides the card, telling the root.
    fn hide_card(&mut self, cx: &mut Context<Self>) {
        if self.card.shown.take().is_some() {
            self.card.model = None;
            self.card.on_card = false;
            cx.emit(PaneEvent::HideLinearCard);
            cx.notify();
        }
    }

    /// Settles the card once the listeners of the event being handled ran.
    fn settle_card_later(cx: &mut Context<Self>) {
        let pane = cx.entity().downgrade();
        cx.defer(move |cx| {
            // Fails only when the pane is gone, and its card with it.
            pane.update(cx, TerminalPane::settle_card).ok();
        });
    }

    /// Hides the card once the pointer is on neither its link nor the card.
    fn settle_card(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.card.shown else {
            return;
        };
        if !self.card.on_card && self.card.under.as_ref() != Some(&shown.link) {
            self.hide_card(cx);
        }
    }

    /// The pointer moved onto the card (`over`) or off it.
    fn on_card_hover(&mut self, over: bool, cx: &mut Context<Self>) {
        self.card.on_card = over;
        if !over {
            Self::settle_card_later(cx);
        }
    }

    /// The content generation and display offset links are read at now.
    fn card_key(&self) -> (u64, usize) {
        (self.content_generation, self.term.display_offset())
    }

    /// Where the card of `link` sits: just below the hovered row, at the
    /// link's first column on that row.
    fn card_anchor(&self, link: &TerminalLink) -> Option<Point<Pixels>> {
        let (row, col) = self.links.cell?;
        let (origin, cell) = self.layout?;
        let (line, _) = self.grid_point(row, col);
        let start = link
            .segments
            .iter()
            .find(|segment| segment.row == line)
            .map_or(col, |segment| segment.start_column);
        #[expect(clippy::cast_precision_loss, reason = "grid positions are small")]
        let at = origin
            + point(
                px(start as f32 * cell.width),
                px((row + 1) as f32 * cell.height),
            );
        Some(at)
    }

    /// Restates the grid rows of the hovered issue link and of the shown
    /// card's link at the display offset now, so each names the viewport
    /// cells it named: output arriving while the pane is scrolled back
    /// raises the offset and lowers every history line alike, and leaves
    /// the text on screen where it was.
    fn rebase_card(&mut self) {
        let now = self.term.display_offset();
        let from = std::mem::replace(&mut self.card.offset, now);
        if from == now {
            return;
        }
        if let Some(under) = &mut self.card.under {
            rebase_link(under, from, now);
        }
        if let Some(shown) = &mut self.card.shown {
            rebase_link(&mut shown.link, from, now);
        }
    }

    /// The pane stopped being drawn: it forgets the cell under the pointer
    /// and the issue link there, disarms the rest timer and hides its card,
    /// so a later Ctrl press or rest shows nothing until the pointer moves
    /// over it again.
    pub(crate) fn forget_hover(&mut self, cx: &mut Context<Self>) {
        self.links.cell = None;
        self.card.under = None;
        self.card.deadline = None;
        self.card.timer = None;
        self.card.on_card = false;
        self.hide_card(cx);
    }

    /// Hides the card whose link no longer takes the viewport cells it was
    /// shown at: a scroll or new output moved it, or new output overwrote
    /// it. Output that scrolls a scrolled-back pane's history moves no
    /// text on screen, so it keeps the card.
    fn check_card(&mut self, cx: &mut Context<Self>) {
        self.rebase_card();
        let key = self.card_key();
        let Some(shown) = &self.card.shown else {
            return;
        };
        if shown.read_at == key {
            return;
        }
        let kept = self.link_still_shown(&shown.link);
        match self.card.shown.as_mut() {
            Some(shown) if kept => shown.read_at = key,
            _ => self.hide_card(cx),
        }
    }

    /// Whether `link` still takes the cells it was read at.
    fn link_still_shown(&self, link: &TerminalLink) -> bool {
        let Some(segment) = link.segments.first() else {
            return false;
        };
        let offset = i64::try_from(self.term.display_offset()).unwrap_or(i64::MAX);
        let Ok(row) = usize::try_from(i64::from(segment.row).saturating_add(offset)) else {
            return false;
        };
        row < self.term.size().rows
            && self.link_at(row, segment.start_column).as_ref() == Some(link)
    }

    /// The root says what the card shows; kept only while one is shown.
    pub(crate) fn set_linear_card(&mut self, card: Card, cx: &mut Context<Self>) {
        if self.card.shown.is_some() && self.card.model.as_ref() != Some(&card) {
            self.card.model = Some(card);
            cx.notify();
        }
    }

    /// Another pane's card took this one's place.
    pub(crate) fn drop_linear_card(&mut self, cx: &mut Context<Self>) {
        if self.card.shown.take().is_some() {
            self.card.model = None;
            self.card.on_card = false;
            cx.notify();
        }
    }

    /// The lines of the card the pane shows, top to bottom; `None` while it
    /// shows none.
    #[must_use]
    pub fn linear_card_lines(&self) -> Option<Vec<String>> {
        self.linear_card().map(Card::lines)
    }

    /// The card the pane holds, once the root said what it shows; `None`
    /// while it holds none.
    pub(crate) fn linear_card(&self) -> Option<&Card> {
        self.card.shown.as_ref()?;
        self.card.model.as_ref()
    }

    /// The card's Open in Linear or title was clicked: opens the issue as a
    /// Ctrl+click on its link does, at the address the card names.
    fn open_card(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.card.shown else {
            return;
        };
        let mut link = shown.link.clone();
        let at = shown.at;
        if let Some(card) = &self.card.model {
            link.target.clone_from(&card.open_url);
        }
        cx.emit(PaneEvent::OpenLink {
            link,
            base_dirs: self.base_dirs.clone(),
            session: self.session_id().map(str::to_owned),
            action: LinkAction::DefaultApp,
            at,
        });
    }

    /// The card the pane shows, once the root said what it shows; none on
    /// the phone, which draws the card it holds itself.
    fn card_element(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.phone_links {
            return None;
        }
        self.check_card(cx);
        let at = self.card.shown.as_ref()?.at;
        let card = self.card.model.as_ref()?;
        let pane = cx.entity().downgrade();
        let hovered = pane.clone();
        let actions = CardActions {
            open: Rc::new(move |_, cx| {
                // Fails only when the pane is gone, and its card with it.
                pane.update(cx, TerminalPane::open_card).ok();
            }),
            hover: Box::new(move |over, _, cx| {
                // Fails only when the pane is gone, and its card with it.
                hovered
                    .update(cx, |this, cx| this.on_card_hover(over, cx))
                    .ok();
            }),
        };
        Some(linear_card_view::card_at(
            &self.pane_id,
            card,
            at,
            actions,
            cx,
        ))
    }

    /// Asks the root to check the spaced readings of the link under a
    /// Ctrl+hover, once each.
    fn check_spaced(&mut self, cx: &mut Context<Self>) {
        let Some((row, col)) = self.links.cell.filter(|_| self.links.active) else {
            return;
        };
        // Fills the cache for the hovered line.
        self.link_at(row, col);
        let (line, col) = self.grid_point(row, col);
        let checks = self
            .links
            .cache
            .borrow_mut()
            .as_mut()
            .map_or_default(|cached| cached.spaced_to_check(line, col));
        for mut check in checks {
            check.base_dirs.clone_from(&self.base_dirs);
            cx.emit(PaneEvent::CheckSpacedLink(check));
        }
    }

    /// A spaced reading of the link starting at `origin` exists: the link is
    /// read at that length from now on, unless the content or the hovered
    /// line changed since the check was sent under `key`. While the link
    /// under the pointer would change without the pointer being on the
    /// reading, the hover stays and only the confirmed reading is kept.
    pub(crate) fn widen_link(
        &mut self,
        key: (u64, i32),
        origin: LinkSegment,
        widened: TerminalLink,
        cx: &mut Context<Self>,
    ) {
        let hovered = self.links.cell.map(|(row, col)| self.grid_point(row, col));
        // Whether the reading exists is a fact about the disk, not the
        // pointer: it is kept for later hovers even when the hover now stays.
        let answer = self.links.cache.borrow_mut().as_mut().map(|cached| {
            let confirmed = cached
                .confirmed(&widened)
                .filter(|_| cached.answers(key, origin));
            (confirmed, cached.widen(key, origin, hovered, widened))
        });
        let Some((confirmed, widened)) = answer else {
            return;
        };
        if let Some(confirmed) = confirmed {
            let kept = &mut self.links.confirmed;
            kept.retain(|reading| *reading != confirmed);
            if kept.len() >= CONFIRMED_LIMIT {
                kept.remove(0);
            }
            kept.push(confirmed);
        }
        if widened {
            cx.notify();
        }
    }

    /// The grid line and column of viewport cell (`row`, `col`).
    fn grid_point(&self, row: usize, col: usize) -> (i32, usize) {
        let cell = ViewportCell {
            row,
            col,
            side: Side::Left,
        };
        let point = cell.to_point(self.term.display_offset());
        (point.line.0, point.column.0)
    }

    /// Holds link mode while Ctrl is down, in this pane whether it has the
    /// focus or not.
    /// Only a pane with a hovered cell repaints, since only it can underline.
    pub fn set_link_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.links.active != on {
            self.links.active = on;
            if self.links.cell.is_some() {
                cx.notify();
            }
            self.check_spaced(cx);
            self.card_on_ctrl(cx);
        }
    }

    /// The pointer left the window: no cell is hovered, so nothing is
    /// underlined, and the card goes unless the pointer left from it.
    fn clear_hover(&mut self, cx: &mut Context<Self>) {
        if self.links.cell.take().is_some() {
            cx.notify();
        }
        self.follow_card(cx);
    }

    /// The link Ctrl+hover underlines: the one a Ctrl+click would open under
    /// the mouse while Ctrl is held, the selection read as a path, else the
    /// detected link.
    pub fn hovered_link(&self) -> Option<TerminalLink> {
        let (row, col) = self.links.cell.filter(|_| self.links.active)?;
        self.link_under(row, col)
    }

    /// The link a Ctrl+click on viewport cell (`row`, `col`) opens: the
    /// selection read as a path, else the detected link.
    fn link_under(&self, row: usize, col: usize) -> Option<TerminalLink> {
        self.selection_link_at(row, col)
            .or_else(|| self.link_at(row, col))
    }

    /// The selection read as a path, when viewport cell (`row`, `col`) is
    /// inside it and no detected link holds the whole selection.
    fn selection_link_at(&self, row: usize, col: usize) -> Option<TerminalLink> {
        let (line, grid_col) = self.grid_point(row, col);
        if !self.term.selection_covers(line, grid_col) {
            return None;
        }
        let (start, end) = self.term.selection_bounds()?;
        let inside_a_link = self
            .link_at(row, col)
            .is_some_and(|link| !selection_reaches_beyond(&link, start, end));
        if inside_a_link {
            return None;
        }
        selection_link(&self.term.selection_text()?, start, end)
    }

    /// The link whose own characters take viewport cell (`row`, `col`). The
    /// links around a grid line are detected again only once the terminal's
    /// content changed or another line is hovered.
    fn link_at(&self, row: usize, col: usize) -> Option<TerminalLink> {
        let (line, col) = self.grid_point(row, col);
        let key = (self.content_generation, line);
        let mut cache = self.links.cache.borrow_mut();
        if cache.as_ref().is_none_or(|cached| cached.key != key) {
            let (links, rows) = self
                .term
                .link_window(line)
                .map_or_default(|window| (window.links(&self.issues), window.row_texts()));
            *cache = Some(CachedLinks::rebuilt(
                key,
                links,
                rows,
                &self.links.confirmed,
            ));
        }
        cache
            .as_ref()?
            .links
            .iter()
            .find(|link| link.covers(line, col))
            .cloned()
    }

    /// The cell under `position` when it lies on the grid itself rather
    /// than its padding.
    fn cell_within(&self, position: Point<Pixels>) -> Option<ViewportCell> {
        let (origin, cell) = self.layout?;
        let x = (position.x - origin.x) / px(1.0);
        let y = (position.y - origin.y) / px(1.0);
        let size = self.term.size();
        #[expect(clippy::cast_precision_loss, reason = "grid dimensions are small")]
        let (width, height) = (
            size.cols as f32 * cell.width,
            size.rows as f32 * cell.height,
        );
        let inside = (0.0..width).contains(&x) && (0.0..height).contains(&y);
        if inside { self.cell_at(position) } else { None }
    }

    /// The viewport cells the hovered link's own characters take, row by
    /// row.
    fn hovered_link_cells(&self) -> Option<Vec<LinkCell>> {
        let link = self.hovered_link()?;
        Some(link_cells(
            &link,
            self.term.display_offset(),
            self.term.size(),
        ))
    }

    /// The issue links on screen, which are always underlined, Ctrl held or
    /// not. They are read again only once the terminal's content, the host's
    /// Linear context or the scroll changed.
    pub fn underlined_issue_links(&self) -> Vec<TerminalLink> {
        self.with_underlined(<[TerminalLink]>::to_vec)
    }

    /// The viewport cells of every issue link on screen, row by row.
    fn underlined_issue_cells(&self) -> Vec<LinkCell> {
        let (offset, size) = (self.term.display_offset(), self.term.size());
        self.with_underlined(|links| {
            links
                .iter()
                .flat_map(|link| link_cells(link, offset, size))
                .collect()
        })
    }

    /// `read` over the issue links on screen, read again first when the
    /// content, the context or the scroll changed since they were last read.
    fn with_underlined<R>(&self, read: impl FnOnce(&[TerminalLink]) -> R) -> R {
        let key = (self.content_generation, self.term.display_offset());
        let mut cache = self.links.underlined.borrow_mut();
        if cache.as_ref().is_none_or(|(at, _)| *at != key) {
            let links = self.term.visible_link_window().issue_links(&self.issues);
            *cache = Some((key, links));
        }
        read(cache.as_ref().map_or(&[], |(_, links)| links.as_slice()))
    }

    /// The cells drawn underlined that take the pointing hand: on the phone
    /// every link on screen's (issue links among them), else the hovered
    /// link's.
    fn underlined_cells(&self) -> Option<Vec<LinkCell>> {
        if !self.phone_links {
            return self.hovered_link_cells();
        }
        let cells = self.visible_link_cells();
        (!cells.is_empty()).then_some(cells)
    }

    /// The cells underlined at all times besides [`Self::underlined_cells`]:
    /// a desktop pane's issue links. The phone's are already among every
    /// link on screen.
    fn always_underlined_cells(&self) -> Vec<LinkCell> {
        if self.phone_links {
            return Vec::new();
        }
        self.underlined_issue_cells()
    }

    /// The cells of every link on screen, read again only once the content
    /// or the scroll offset changed.
    fn visible_link_cells(&self) -> Vec<LinkCell> {
        let offset = self.term.display_offset();
        let key = (self.content_generation, offset);
        let mut cache = self.visible_links.borrow_mut();
        if let Some(cached) = cache.as_ref().filter(|cached| cached.key == key) {
            return cached.cells.clone();
        }
        let cells = self.scan_visible_links(offset);
        *cache = Some(VisibleLinks {
            key,
            cells: cells.clone(),
        });
        cells
    }

    /// Reads the links of every row on screen at scroll `offset`, one link
    /// window at a time from the top row down, and returns their cells.
    fn scan_visible_links(&self, offset: usize) -> Vec<LinkCell> {
        let size = self.term.size();
        let (top, _) = self.grid_point(0, 0);
        let (bottom, _) = self.grid_point(size.rows.saturating_sub(1), 0);
        let mut found: Vec<TerminalLink> = Vec::new();
        let mut line = top;
        while line <= bottom {
            let Some(window) = self.term.link_window(line) else {
                break;
            };
            let last = window.row_texts().last().map_or(line, |(row, _)| *row);
            for link in window.links(&self.issues) {
                if !found.contains(&link) {
                    found.push(link);
                }
            }
            line = last.max(line) + 1;
        }
        found
            .iter()
            .flat_map(|link| link_cells(link, offset, size))
            .collect()
    }

    /// Reports motion to `position`, once per cell entered.
    fn report_motion(
        &mut self,
        button: mouse::Button,
        modifiers: Modifiers,
        cell: ViewportCell,
        position: Point<Pixels>,
    ) {
        if self.last_motion == Some((cell.row, cell.col)) {
            return;
        }
        self.last_motion = Some((cell.row, cell.col));
        self.report(button, mouse::ReportKind::Motion, modifiers, position, true);
    }

    /// Ends a reported press, or a selection: a click that selected nothing
    /// clears it, and a real selection is copied when copy-on-select is on.
    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.phone_link_release(event, cx) {
            return;
        }
        let Some(button) = report_button(event.button) else {
            return;
        };
        let gesture = self.tracker.up(button);
        // A release ends a press on the pane only when a gesture was in
        // progress; any other release outside the pane is not its input.
        if gesture.is_some() {
            self.note_input();
        }
        match gesture {
            Some(Gesture::Report) => {
                // Shift is how a right press reaches the program, so its
                // release, like its press, is reported without it.
                let modifiers = if button == mouse::Button::Right {
                    without_shift(event.modifiers)
                } else {
                    event.modifiers
                };
                self.report(
                    button,
                    mouse::ReportKind::Release,
                    modifiers,
                    event.position,
                    false,
                );
                return;
            }
            Some(Gesture::Select) => {}
            None => return,
        }
        if !self.term.has_selection() {
            self.term.clear_selection();
        } else if let Some(text) =
            mouse::copy_on_select(CopyOnSelect::get(cx), self.term.selection_text())
        {
            cx.emit(PaneEvent::Copied { text });
        }
        cx.notify();
    }
}

/// The number of pastes this process has logged, shared by every pane, so a
/// paste's number names exactly one of them.
static PASTES: AtomicU64 = AtomicU64::new(0);

/// The image a paste on the clipboard `item` uploads, with the name it goes
/// under: GPUI's first non-empty image entry that is not a BMP, else the
/// bitmap the system clipboard holds as a PNG (Windows), else that BMP entry
/// as it is, else `None`. A failed bitmap read is logged and the BMP still
/// goes up.
fn pasted_image(item: Option<&ClipboardItem>, cx: &App) -> Option<(String, Vec<u8>)> {
    // A bitmap goes to the app's own reader below, which sends it as a PNG
    // and keeps a `CF_DIBV5` alpha channel.
    if let Some(image) = first_image(item, |format| *format != gpui::ImageFormat::BMP) {
        return Some(named_paste(image));
    }
    match clipboard_image::bitmap_reader(cx)() {
        Ok(Some(png)) => return Some(("paste.png".to_owned(), png)),
        Ok(None) => {}
        Err(err) => tracing::warn!("reading the clipboard's bitmap failed: {err:#}"),
    }
    // What the reader cannot turn into a PNG goes up as the BMP it is.
    first_image(item, |format| *format == gpui::ImageFormat::BMP).map(named_paste)
}

/// The first of `item`'s entries that is a non-empty image `wanted` accepts.
fn first_image(
    item: Option<&ClipboardItem>,
    wanted: impl Fn(&gpui::ImageFormat) -> bool,
) -> Option<&gpui::Image> {
    item?.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::Image(image) if !image.bytes.is_empty() && wanted(&image.format) => {
            Some(image)
        }
        _ => None,
    })
}

/// `image` as the upload it goes up as: its bytes under a name from its
/// format.
fn named_paste(image: &gpui::Image) -> (String, Vec<u8>) {
    (
        format!("paste.{}", paste_upload::extension_of(&image.format)),
        image.bytes.clone(),
    )
}

/// The next paste's number, counted from one for the process.
fn next_paste_number() -> u64 {
    PASTES.fetch_add(1, Ordering::Relaxed) + 1
}

/// The line a paste logs: what was sent and how big it was, never the text.
fn paste_log_line(
    n: u64,
    session: &str,
    chars: usize,
    bracketed: bool,
    sent_bytes: usize,
) -> String {
    format!(
        "paste#{n} session={session} chars={chars} bracketed={bracketed} sent_bytes={sent_bytes}"
    )
}

/// The byte range of the UTF-16 range `range` in `text`, clamped to it.
fn utf8_range(text: &str, range: &Range<usize>) -> Range<usize> {
    let end = offset_from_utf16(text, range.end);
    offset_from_utf16(text, range.start).min(end)..end
}

fn utf16_len(text: &str) -> usize {
    offset_to_utf16(text, text.len())
}

/// The document the platform sees while the pane holds no composition: one
/// character, so a soft keyboard's Backspace has a unit it can replace with
/// nothing, which the terminal deletes.
const PHANTOM_DOCUMENT: &str = " ";

/// What the soft keyboard's Backspace sends, as a keyboard's own key does.
const BACKSPACE: u8 = 0x7f;

/// The phantom document's length in UTF-16 units.
fn phantom_len() -> usize {
    PHANTOM_DOCUMENT.encode_utf16().count()
}

/// The cell the IME anchors to and the composition is drawn from: the
/// cursor's, shown or hidden, or the grid's top-left cell without one.
fn anchor_cell(snap: &Snapshot) -> (usize, usize) {
    snap.cursor_point.unwrap_or_default()
}

/// Clears the dead key Windows still holds after the pane resolved its
/// accent, so the next letter is not composed with it: translating a Space
/// consumes a pending dead key. The key state is all up, so a held modifier
/// cannot change the translation. A negative length means a dead key is
/// still pending, so the translation runs once more.
#[cfg(windows)]
fn flush_dead_key() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MAPVK_VK_TO_VSC, MapVirtualKeyW, ToUnicodeEx, VK_SPACE,
    };
    let state = [0u8; 256];
    let space = u32::from(VK_SPACE.0);
    // SAFETY: plain lookups for this thread's layout and a key's scan code.
    let (layout, scan) = unsafe { (GetKeyboardLayout(0), MapVirtualKeyW(space, MAPVK_VK_TO_VSC)) };
    let mut out = [0u16; 8];
    for _ in 0..2 {
        // SAFETY: translates into a local buffer; flags 0 let the call
        // consume the pending dead key, and its output is discarded.
        let len = unsafe { ToUnicodeEx(space, scan, &state, &mut out, 0, Some(layout)) };
        if len >= 0 {
            break;
        }
    }
}

#[cfg(not(windows))]
fn flush_dead_key() {}

impl TerminalPane {
    /// The soft keyboard's Backspace: asked of the typed filter first as
    /// DEL, so an armed Ctrl on the phone's key bar makes it Ctrl+Backspace
    /// and disarms; else DEL is sent as it is.
    fn soft_backspace(&mut self, cx: &mut Context<Self>) {
        let backspace = char::from(BACKSPACE).to_string();
        if let Some(filter) = self.typed_filter.as_mut()
            && let Some(keystroke) = filter(&backspace, cx)
        {
            self.press(&keystroke, cx);
            return;
        }
        self.note_input();
        self.term.clear_selection();
        self.send_input(&[BACKSPACE], cx);
    }
}

/// Text from the platform: typed characters and the IME. Only committed
/// text is sent; the composition before it is held and drawn at the cursor.
impl EntityInputHandler for TerminalPane {
    // The iOS text-input bridge treats a handler with no document length as
    // ineligible for the keyboard, and its Backspace reads the unit before
    // the caret: the pane reports the composition it holds, or a phantom
    // document of one unit that a Backspace replaces with nothing.
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.document_len())
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let Some(marked) = self.marked.as_deref() else {
            let phantom = 0..phantom_len();
            if range_utf16 == phantom {
                adjusted_range.replace(phantom);
                return Some(PHANTOM_DOCUMENT.to_owned());
            }
            adjusted_range.replace(range_utf16.clone());
            return Some(String::new());
        };
        let range = utf8_range(marked, &range_utf16);
        adjusted_range
            .replace(offset_to_utf16(marked, range.start)..offset_to_utf16(marked, range.end));
        marked.get(range).map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.document_len();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_deref()
            .filter(|_| !self.dead_key)
            .map(|marked| 0..utf16_len(marked))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.drop_marked(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_key_char = None;
        let marked = self.marked.take();
        if text.is_empty() {
            match (marked, range_utf16) {
                // The platform replaced the phantom document's unit with
                // nothing: a Backspace, which the terminal deletes. The
                // phantom stays, so the next one deletes again.
                (None, Some(range)) if range == (0..phantom_len()) => {
                    self.soft_backspace(cx);
                }
                // A range of the composition: the marked text loses it and no
                // program sees the edit.
                (Some(marked), Some(range)) => {
                    let removed = utf8_range(&marked, &range);
                    let mut rest = marked;
                    rest.replace_range(removed, "");
                    self.marked = (!rest.is_empty() && self.accepts_input()).then_some(rest);
                }
                _ => {}
            }
            cx.notify();
            return;
        }
        if let Some(filter) = self.typed_filter.as_mut()
            && let Some(keystroke) = filter(text, cx)
        {
            self.press(&keystroke, cx);
            return;
        }
        // iOS delivers Return as an inserted line break, never as a key.
        let bytes: &[u8] = if text == "\n" { b"\r" } else { text.as_bytes() };
        self.note_input();
        self.term.clear_selection();
        self.send_input(bytes, cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last_key_char = self.last_key_char.take();
        let composing = self.marked.is_some();
        let mut marked = self.marked.take().unwrap_or_default();
        let range = range_utf16.map_or(0..marked.len(), |range| utf8_range(&marked, &range));
        marked.replace_range(range, new_text);
        self.dead_key = !composing && last_key_char.as_deref() == Some(marked.as_str());
        self.marked = (!marked.is_empty() && self.accepts_input()).then_some(marked);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (origin, cell) = self.layout?;
        let (row, col) = anchor_cell(&self.term.snapshot());
        #[expect(clippy::cast_precision_loss, reason = "grid coordinates are small")]
        let at = point(
            origin.x + px(col as f32 * cell.width),
            origin.y + px(row as f32 * cell.height),
        );
        Some(Bounds::new(at, size(px(cell.width), px(cell.height))))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

fn report_button(button: MouseButton) -> Option<mouse::Button> {
    match button {
        MouseButton::Left => Some(mouse::Button::Left),
        MouseButton::Middle => Some(mouse::Button::Middle),
        MouseButton::Right => Some(mouse::Button::Right),
        MouseButton::Navigate(_) => None,
    }
}

/// `modifiers` with Shift released: a Shift+right-click reaches the program
/// as a plain right-button report.
fn without_shift(modifiers: Modifiers) -> Modifiers {
    Modifiers {
        shift: false,
        ..modifiers
    }
}

// The frame band sits inside the padding, so the widest one leaves the
// render a non-negative inset.
const _: () = assert!(crate::PADDING >= *protocol::TERMINAL_FRAME_WIDTHS.end() as f32);

impl Render for TerminalPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let window_id = window.window_handle().window_id();
        if self.blur.as_ref().is_none_or(|(id, _)| *id != window_id) {
            let blur = cx.on_blur(&self.focus, window, |pane, _, cx| pane.drop_marked(cx));
            self.blur = Some((window_id, blur));
        }
        let family = self.resolved_family(window);
        let font_settings = self.font.clone();
        let view = cx.entity();
        let gesture_view = view.clone();
        let exit_view = view.clone();
        let input_view = view.clone();
        let focus = self.focus.clone();
        let (grid_fill, ring_fill) = self.fills();
        let band = f32::from(self.frame_width);
        let grid = canvas(
            move |bounds, window, cx| {
                let m = metrics(window, family, &font_settings);
                let t = ui_theme::theme(cx);
                let (snap, marked, link, issues, relaid) = view.update(cx, |v, _| {
                    let relaid = v.lay_out(bounds, &m);
                    let snap = v.term.snapshot();
                    let phone = v.phone_links;
                    let issues = underline_cells(v.always_underlined_cells(), phone, &t);
                    let link = v
                        .underlined_cells()
                        .map(|cells| underline_cells(cells, phone, &t));
                    (snap, v.marked.clone(), link, issues, relaid)
                });
                // The gutter was built before this layout, from the last one:
                // a resize moves the anchors and a new cell height the rows,
                // so the dots are rebuilt in another frame. A notify made
                // while the frame draws is dropped, so it waits for the draw.
                if relaid {
                    let pane = view.clone();
                    window.defer(cx, move |_, cx| pane.update(cx, |_, cx| cx.notify()));
                }
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                // On a desktop pane issue links are underlined always, the
                // hovered link only under Ctrl, and only the latter takes the
                // pointing hand; on the phone every link on screen is.
                let pointing = link.is_some();
                let mut underline = link.unwrap_or_default();
                underline.extend(issues);
                (m, snap, marked, pointing, underline, hitbox)
            },
            move |bounds, (m, snap, marked, pointing, underline, hitbox), window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, input_view), cx);
                if pointing {
                    window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                }
                // Window-wide, so a drag keeps going once the pointer leaves
                // the pane, and a hovered link ends when it does.
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let over = hitbox.is_hovered(window);
                        gesture_view.update(cx, |pane, cx| {
                            pane.on_gesture_move(event, cx);
                            pane.on_hover_move(event, over, cx);
                        });
                    }
                });
                // Leaving the window sends no move, so the hovered cell
                // would otherwise outlive the pointer.
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        exit_view.update(cx, TerminalPane::clear_hover);
                    }
                });
                window.paint_quad(fill(bounds, to_rgba(grid_fill)));
                paint_grid(bounds, &snap, &underline, &m, window, cx);
                if let Some(text) = marked {
                    paint_preedit(bounds.origin, &snap, &text, &m, window, cx);
                }
            },
        );
        let gutter = if self.has_gutter() {
            Some(self.gutter(cx))
        } else {
            None
        };
        let mut pane = div()
            .size_full()
            .bg(to_rgba(grid_fill))
            .border(px(band))
            .border_color(to_rgba(ring_fill))
            .p(px(crate::PADDING - band))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll(cx.listener(Self::on_scroll))
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, window, _| {
                this.focused_at_press = this.focus.is_focused(window);
            }))
            .on_any_mouse_down(cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move));
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            pane = pane
                .on_mouse_up(button, cx.listener(Self::on_mouse_up))
                .on_mouse_up_out(button, cx.listener(Self::on_mouse_up));
        }
        let tip = self.link_tip(cx);
        let pane = match gutter {
            Some(gutter) => pane
                .flex()
                .flex_row()
                .child(gutter)
                .child(grid.flex_1().h_full()),
            None => pane.child(grid.size_full()),
        };
        pane.children(tip).children(self.card_element(cx))
    }
}

/// The tip `text` naming the gestures of a hovered link in pane `pane_id`,
/// at window point `at` and kept inside the window: a terminal's, or a
/// followed transcript's.
pub(crate) fn link_tip_at(
    pane_id: &str,
    text: &'static str,
    at: Point<Pixels>,
    cx: &App,
) -> AnyElement {
    let pane = pane_id.to_owned();
    let t = ui_theme::theme(cx);
    let tip = div()
        .px(px(6.0))
        .py(px(2.0))
        .font_family(fonts::ui_family(cx))
        .bg(gpui::rgb(t.popover))
        .border_1()
        .border_color(gpui::rgb(t.popover_edge))
        .rounded(px(10.0))
        .text_size(fonts::ui_px(cx, 12.0))
        .text_color(gpui::rgb(t.text))
        .driver_id(move || format!("pane-link-tip-{pane}={text}"))
        .child(text);
    let tip = anchored().position(at).snap_to_window().child(tip);
    deferred(tip).with_priority(1).into_any_element()
}

impl TerminalPane {
    /// What a Ctrl+click `event` on `link` asks the root for: the link menu at
    /// the click for a Ctrl+Shift+click or a Ctrl+right-click on a path; else
    /// the open itself, a path in its default app (VS Code at a `:line`), a
    /// URL in the browser.
    fn link_click(&self, link: TerminalLink, event: &MouseDownEvent) -> PaneEvent {
        let base_dirs = self.base_dirs.clone();
        let session = self.session_id().map(str::to_owned);
        let asks_menu = event.modifiers.shift || event.button == MouseButton::Right;
        if matches!(link.kind, LinkKind::Path) && asks_menu {
            return PaneEvent::LinkMenu {
                link,
                base_dirs,
                session,
                at: event.position,
            };
        }
        PaneEvent::OpenLink {
            link,
            base_dirs,
            session,
            action: LinkAction::DefaultApp,
            at: event.position,
        }
    }

    /// The tip naming the gestures of the link Ctrl+hover underlines, just
    /// below the hovered cell and kept inside the window. An issue link has
    /// its card instead, which carries the tip's line at its foot.
    fn link_tip(&self, cx: &App) -> Option<AnyElement> {
        let link = self
            .hovered_link()
            .filter(|link| link.kind != LinkKind::Issue)?;
        let (row, col) = self.links.cell?;
        let (origin, cell) = self.layout?;
        #[expect(clippy::cast_precision_loss, reason = "grid positions are small")]
        let at = origin
            + point(
                px(col as f32 * cell.width),
                px((row + 1) as f32 * cell.height),
            );
        // The root folds the host's and the client's part into one flag.
        let follows = click_follows(&FollowFacts {
            link: &link,
            remote: self.follows_logs,
            followable: self.session_id().is_some(),
            desktop: self.follows_logs,
        });
        let text = tip_text(link.kind, follows);
        Some(link_tip_at(&self.pane_id, text, at, cx))
    }
}

/// What "Re-run command" types for `command` (see
/// [`TerminalPane::rerun_bytes`]), `bracketed` saying whether the terminal
/// takes a bracketed paste.
fn rerun_bytes(command: &str, bracketed: bool) -> Option<Vec<u8>> {
    // A carriage return would press Enter partway through the command.
    if command.contains('\r') {
        return None;
    }
    if !command.contains('\n') {
        return Some(command.as_bytes().to_vec());
    }
    if !bracketed || command.contains('\x1b') {
        return None;
    }
    Some(format!("\x1b[200~{command}\x1b[201~").into_bytes())
}

/// The dot of a finished command whose prompt is on viewport row
/// `dot.row`, with its exit and duration as its tooltip. A press on it asks
/// the root for the command's menu and stops there, so the gutter's own
/// press handling never sees it.
fn gutter_dot(
    pane_id: &str,
    n: usize,
    dot: ShellDot,
    line_height: f32,
    cx: &mut Context<TerminalPane>,
) -> impl IntoElement {
    let t = ui_theme::theme(cx);
    let selector = format!("shell-dot-{pane_id}-{n}");
    #[expect(clippy::cast_precision_loss, reason = "a viewport row is small")]
    let top = dot.row as f32 * line_height + (line_height - DOT) / 2.0;
    div()
        .id(SharedString::from(selector.clone()))
        .driver_id(move || selector.clone())
        .absolute()
        .left(px(DOT_LEFT))
        .top(px(top))
        .size(px(DOT))
        .rounded_full()
        .bg(dot_color(dot.status, &t))
        .border_1()
        .border_color(gpui::rgba(t.shell_mark_border))
        .tooltip(crate::tooltip(dot.tooltip))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |pane, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                pane.open_shell_menu(n, cx);
            }),
        )
}

/// Green for a command that exited 0, red for any other code, muted for one
/// the shell gave no code for.
fn dot_color(status: ShellStatus, t: &UiTheme) -> Rgba {
    gpui::rgb(match status {
        ShellStatus::Ok => t.waiting,
        ShellStatus::Fail => t.danger,
        ShellStatus::Unknown => t.muted,
    })
}

fn cell_size(m: &Metrics) -> CellSize {
    CellSize {
        width: m.cell_width / px(1.0),
        height: m.line_height / px(1.0),
    }
}

struct Metrics {
    cell_width: Pixels,
    line_height: Pixels,
    font_size: Pixels,
    /// The font normal text draws in: the settings' family, at the settings'
    /// weight.
    font: Font,
}

/// The standard ligatures' font feature.
const LIGA: FontFeatureTag = FontFeatureTag::expect_valid(*b"liga");

/// The contextual ligatures' font feature.
const CLIG: FontFeatureTag = FontFeatureTag::expect_valid(*b"clig");

/// The font the terminal draws in: `family` at `weight`, with every ligature
/// feature off. A ligature draws `->` as one substituted glyph, and the
/// per-cell width lock then shifts every glyph after it one cell left. A
/// family without a face at `weight` draws its nearest one.
pub(crate) fn terminal_font(family: SharedString, weight: u16) -> Font {
    Font {
        weight: FontWeight(f32::from(weight)),
        features: FontFeatures::new([(FontFeatureTag::CALT, 0), (LIGA, 0), (CLIG, 0)]),
        ..font(family)
    }
}

fn metrics(window: &Window, family: SharedString, settings: &FontSettings) -> Metrics {
    let font = terminal_font(family, settings.weight);
    let text = window.text_system();
    let font_id = text.resolve_font(&font);
    let font_size = px(settings.size);
    let cell_width = text
        .advance(font_id, font_size, 'm')
        .map_or(px(settings.size * 0.6), |s| s.width);
    let ascent = text.ascent(font_id, font_size) / px(1.0);
    let descent = text.descent(font_id, font_size) / px(1.0);
    Metrics {
        cell_width,
        line_height: px(fonts::line_height(ascent, descent, settings.size)),
        font_size,
        font,
    }
}

fn grid_size(bounds: Bounds<Pixels>, m: &Metrics) -> GridSize {
    let fit = |avail: Pixels, unit: Pixels| {
        let n = (avail / unit).floor();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped, small count"
        )]
        let n = n.max(1.0) as usize;
        n
    };
    GridSize {
        cols: fit(bounds.size.width, m.cell_width),
        rows: fit(bounds.size.height, m.line_height),
    }
}

fn to_rgba(c: alacritty_terminal::vte::ansi::Rgb) -> Rgba {
    Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: 1.0,
    }
}

fn cell_origin(origin: Point<Pixels>, m: &Metrics, row: usize, col: usize) -> Point<Pixels> {
    #[expect(clippy::cast_precision_loss, reason = "grid coordinates are small")]
    point(
        origin.x + m.cell_width * col as f32,
        origin.y + m.line_height * row as f32,
    )
}

/// The viewport cells `link`'s own characters take, row by row. Rows out of
/// view are left out.
fn link_cells(link: &TerminalLink, display_offset: usize, size: GridSize) -> Vec<LinkCell> {
    let offset = i64::try_from(display_offset).unwrap_or(i64::MAX);
    link.segments
        .iter()
        .filter_map(|segment| {
            let row = usize::try_from(i64::from(segment.row).saturating_add(offset))
                .ok()
                .filter(|row| *row < size.rows)?;
            let end = segment.end_column.min(size.cols);
            (segment.start_column < end).then_some((row, segment.start_column..end, link.kind))
        })
        .collect()
}

/// The colour a link of `kind` is underlined in: on the phone (`phone`) a
/// path's in lilac and an issue's in periwinkle; a web address's, and every
/// link's on the desktop, in its text's own colour (`None`).
fn underline_color(kind: LinkKind, phone: bool, t: &UiTheme) -> Option<u32> {
    match kind {
        LinkKind::Path if phone => Some(t.lilac),
        LinkKind::Issue if phone => Some(t.periwinkle),
        _ => None,
    }
}

/// `cells` with each run's underline colour picked by [`underline_color`].
fn underline_cells(cells: Vec<LinkCell>, phone: bool, t: &UiTheme) -> Vec<UnderlineCell> {
    cells
        .into_iter()
        .map(|(row, cols, kind)| (row, cols, underline_color(kind, phone, t)))
        .collect()
}

/// `link` is the cells underlined after the text: the hovered link's and
/// every issue link's on screen.
fn paint_grid(
    bounds: Bounds<Pixels>,
    snap: &Snapshot,
    link: &[UnderlineCell],
    m: &Metrics,
    window: &mut Window,
    cx: &mut App,
) {
    paint_backgrounds(bounds.origin, &snap.bg, m, window);
    if let Some((row, col)) = snap.cursor {
        paint_cursor(
            cell_origin(bounds.origin, m, row, col),
            snap.cursor_shape,
            snap.caret,
            m,
            window,
        );
    }
    for span in &snap.text {
        if !span.text.trim().is_empty() {
            paint_span(bounds.origin, span, m, window, cx);
        }
    }
    paint_link_underline(bounds.origin, link, snap, m, window);
}

/// A 1px line along the bottom of the link's cells, in its own colour when
/// it has one, else in its text's colour.
fn paint_link_underline(
    origin: Point<Pixels>,
    cells: &[UnderlineCell],
    snap: &Snapshot,
    m: &Metrics,
    window: &mut Window,
) {
    for (row, cols, color) in cells {
        let color = color.map_or_else(|| to_rgba(text_color_at(snap, *row, cols.start)), gpui::rgb);
        let at = cell_origin(origin, m, *row, cols.start);
        #[expect(clippy::cast_precision_loss, reason = "grid coordinates are small")]
        let width = m.cell_width * cols.len() as f32;
        window.paint_quad(fill(
            Bounds::new(
                point(at.x, at.y + m.line_height - px(1.0)),
                size(width, px(1.0)),
            ),
            color,
        ));
    }
}

/// The colour of the text in cell (`row`, `col`); the default foreground
/// over a blank.
fn text_color_at(snap: &Snapshot, row: usize, col: usize) -> alacritty_terminal::vte::ansi::Rgb {
    snap.text
        .iter()
        .find(|span| {
            span.row == row && span.col <= col && col < span.col + span.text.chars().count()
        })
        .map_or(snap.foreground, |span| span.fg)
}

fn paint_backgrounds(origin: Point<Pixels>, spans: &[BgSpan], m: &Metrics, window: &mut Window) {
    for bg in spans {
        #[expect(clippy::cast_precision_loss, reason = "grid coordinates are small")]
        let width = m.cell_width * bg.len as f32;
        window.paint_quad(fill(
            Bounds::new(
                cell_origin(origin, m, bg.row, bg.col),
                size(width, m.line_height),
            ),
            to_rgba(bg.color),
        ));
    }
}

/// Paints the cursor in `shape`. The block is translucent so the glyph under
/// it stays readable; the thin shapes are opaque.
fn paint_cursor(
    at: Point<Pixels>,
    shape: CursorShape,
    caret: alacritty_terminal::vte::ansi::Rgb,
    m: &Metrics,
    window: &mut Window,
) {
    const THICKNESS: f32 = 2.0;
    let color = to_rgba(caret);
    let cell = Bounds::new(at, size(m.cell_width, m.line_height));
    let quad = match shape {
        CursorShape::Block => fill(cell, Rgba { a: 0.55, ..color }),
        CursorShape::Beam => fill(Bounds::new(at, size(px(THICKNESS), m.line_height)), color),
        CursorShape::Underline => fill(
            Bounds::new(
                point(at.x, at.y + m.line_height - px(THICKNESS)),
                size(m.cell_width, px(THICKNESS)),
            ),
            color,
        ),
        CursorShape::HollowBlock => outline(cell, color, BorderStyle::Solid),
        CursorShape::Hidden => return,
    };
    window.paint_quad(quad);
}

/// The decorations a cell's flags ask for, drawn in `fg` unless the cell
/// carries an underline colour of its own. GPUI draws a plain or a wavy
/// underline and nothing between, so dotted and dashed take the plain one and
/// a double underline is the plain one twice as thick.
#[must_use]
pub fn decorations(
    flags: Flags,
    fg: Rgb,
    underline_color: Option<Rgb>,
) -> (Option<UnderlineStyle>, Option<StrikethroughStyle>) {
    let underline = flags
        .intersects(Flags::ALL_UNDERLINES)
        .then(|| UnderlineStyle {
            color: Some(colour(underline_color.unwrap_or(fg))),
            thickness: if flags.contains(Flags::DOUBLE_UNDERLINE) {
                px(2.0)
            } else {
                px(1.0)
            },
            wavy: flags.contains(Flags::UNDERCURL),
        });
    let strikethrough = flags
        .contains(Flags::STRIKEOUT)
        .then(|| StrikethroughStyle {
            color: Some(colour(fg)),
            thickness: px(1.0),
        });
    (underline, strikethrough)
}

fn colour(c: Rgb) -> Hsla {
    to_rgba(c).into()
}

fn text_run(span: &TextSpan, m: &Metrics) -> TextRun {
    let color = to_rgba(span.fg);
    let (underline, strikethrough) = decorations(span.flags, span.fg, span.underline_color);
    TextRun {
        len: span.text.len(),
        font: Font {
            weight: if span.flags.contains(Flags::BOLD) {
                FontWeight(m.font.weight.0.max(FontWeight::BOLD.0))
            } else {
                m.font.weight
            },
            style: if span.flags.contains(Flags::ITALIC) {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..m.font.clone()
        },
        color: color.into(),
        background_color: None,
        underline,
        strikethrough,
    }
}

/// Paints the composition from the anchor cell rightwards: underlined, in the
/// terminal's font and foreground, over its background so the cells beneath
/// do not show through.
fn paint_preedit(
    origin: Point<Pixels>,
    snap: &Snapshot,
    text: &str,
    m: &Metrics,
    window: &mut Window,
    cx: &mut App,
) {
    let color = to_rgba(snap.foreground);
    let run = TextRun {
        len: text.len(),
        font: m.font.clone(),
        color: color.into(),
        background_color: None,
        underline: Some(UnderlineStyle {
            color: Some(color.into()),
            thickness: px(1.0),
            wavy: false,
        }),
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        m.font_size,
        &[run],
        None,
    );
    let (row, col) = anchor_cell(snap);
    let at = cell_origin(origin, m, row, col);
    let width = line.width.max(m.cell_width);
    window.paint_quad(fill(
        Bounds::new(at, size(width, m.line_height)),
        to_rgba(snap.background),
    ));
    if let Err(err) = line.paint(at, m.line_height, gpui::TextAlign::Left, None, window, cx) {
        tracing::error!("painting the IME composition: {err:#}");
    }
}

fn paint_span(
    origin: Point<Pixels>,
    span: &TextSpan,
    m: &Metrics,
    window: &mut Window,
    cx: &mut App,
) {
    let force_width =
        (!span.flags.contains(Flags::WIDE_CHAR) && !span.cluster).then_some(m.cell_width);
    let line = window.text_system().shape_line(
        SharedString::from(span.text.clone()),
        m.font_size,
        &[text_run(span, m)],
        force_width,
    );
    let at = cell_origin(origin, m, span.row, span.col);
    if let Err(err) = line.paint(at, m.line_height, gpui::TextAlign::Left, None, window, cx) {
        tracing::error!("painting row {}: {err:#}", span.row);
    }
}

/// Restates `link`, whose grid rows were read at display offset `from`, at
/// offset `to`, so it names the same viewport cells: a viewport row is its
/// grid line plus the display offset.
fn rebase_link(link: &mut TerminalLink, from: usize, to: usize) {
    let from = i64::try_from(from).unwrap_or(i64::MAX);
    let to = i64::try_from(to).unwrap_or(i64::MAX);
    let shift = from
        .saturating_sub(to)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    link.shift_rows(i32::try_from(shift).unwrap_or_default());
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::time::{Duration, Instant};

    use alacritty_terminal::term::cell::Flags;
    use alacritty_terminal::vte::ansi::Rgb;
    use gpui::{point, px};

    use super::{
        Attachment, CLAIM_WINDOW, CachedLinks, ReplyVerdict, ShellStatus, SizeGate, decorations,
        dot_color, paste_log_line, rebase_link, terminal_font, to_rgba,
    };
    use crate::palette::{DANGER, WAITING};
    use crate::term_input;
    use crate::ui_theme::UiTheme;

    fn attach(attachment: &mut Attachment, id: &str) {
        attachment.attach(id.to_owned(), Instant::now());
    }

    /// Whether a scrollback reply arriving now would be written.
    fn accept_scrollback(attachment: &mut Attachment) -> bool {
        attachment.load.as_mut().is_some_and(|load| {
            let verdict = load.on_reply(None, false, false, || Ok::<_, Infallible>(Vec::new()));
            matches!(verdict, Ok(ReplyVerdict::Accepted(_)))
        })
    }

    /// A session the pane can attach to: idle, so it takes input.
    #[expect(
        clippy::expect_used,
        reason = "a fixture that does not parse fails the spec"
    )]
    fn idle_session(id: &str) -> protocol::SessionSnapshot {
        serde_json::from_value(serde_json::json!({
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
        .expect("session fixture")
    }

    #[gpui::test]
    fn send_input_returns_none_and_keeps_scroll_while_the_host_is_not_accepting(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let sender = crate::hosts::HostSender::for_test(tx, false);
        let clock: crate::Clock = std::sync::Arc::new(Instant::now);
        let pane = cx.new(|cx| {
            super::TerminalPane::new(
                "p1".to_owned(),
                sender.clone(),
                true,
                clock,
                crate::fonts::FontSettings::default(),
                cx,
            )
        });
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(&pane, move |_, event: &super::PaneEvent, _| {
                seen.borrow_mut().push(event.clone());
            })
            .detach();
        });

        let (sent, scrolled, offset) = pane.update(cx, |pane, cx| {
            pane.attach(&idle_session("s1"), &[], cx);
            for line in 0..80 {
                pane.term.feed(format!("line {line}\r\n").as_bytes());
            }
            pane.term.scroll(5);
            let scrolled = pane.term.display_offset();
            let sent = pane.send_input(b"x", cx);
            (sent, scrolled, pane.term.display_offset())
        });
        cx.run_until_parked_with_frame();
        assert!(scrolled > 0, "the pane is scrolled back");
        assert_eq!(sent, None, "nothing is sent");
        assert_eq!(offset, scrolled, "the pane stays scrolled back");
        assert_eq!(*events.borrow(), [super::PaneEvent::InputNotSent]);
        let typed = std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|command| {
                matches!(command, crate::net::NetCommand::Send(msg)
                    if matches!(**msg, protocol::ClientMessage::SendInput { .. }))
            })
            .count();
        assert_eq!(typed, 0, "no input reaches the channel");

        sender.set_accepting(true);
        let sent = pane.update(cx, |pane, cx| {
            (pane.send_input(b"x", cx), pane.term.display_offset())
        });
        assert_eq!(
            sent,
            (Some("s1".to_owned()), 0),
            "an open host takes it, and the pane goes to the live screen"
        );
    }

    #[test]
    fn rebase_link_keeps_the_viewport_cells_a_link_names() {
        let links = crate::links::detect_links("see https://example.com now");
        assert_eq!(links.len(), 1, "the text holds one link");
        let mut link = links[0].clone();
        link.shift_rows(-3);
        let read = link.clone();
        // Read at offset 2, grid line -3 is viewport row -1; at offset 7 that
        // row is grid line -8.
        rebase_link(&mut link, 2, 7);
        assert_eq!(link.start_row, -8, "five more lines in the history");
        assert_eq!(link.end_row, -8);
        assert!(link.segments.iter().all(|segment| segment.row == -8));
        assert_eq!(
            link.start_row + 7,
            read.start_row + 2,
            "the same viewport row"
        );
        rebase_link(&mut link, 7, 2);
        assert_eq!(link, read, "rebasing back restores it");
        rebase_link(&mut link, 4, 4);
        assert_eq!(link, read, "an unchanged offset moves nothing");
    }

    #[test]
    fn stale_spaced_check_does_not_widen_another_link() {
        let links = crate::links::detect_links(r"C:\A B\x.txt and D:\q.txt");
        let mut cached = CachedLinks::new((1, 0), links);
        let texts = |cached: &CachedLinks| -> Vec<String> {
            cached.links.iter().map(|link| link.text.clone()).collect()
        };
        let before = texts(&cached);
        assert_eq!(before, [r"C:\A", r"B\x.txt", r"D:\q.txt"]);

        let mut checks = cached.spaced_to_check(0, 5);
        assert_eq!(
            checks.len(),
            1,
            "the word B is in the first link's spaced reading"
        );
        let Some(check) = checks.pop() else {
            return;
        };
        assert_eq!(cached.spaced_to_check(0, 5), Vec::new(), "sent once");
        let readings: Vec<&str> = check.spaced.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(
            readings,
            [
                r"C:\A B\x.txt and D:\q.txt",
                r"C:\A B\x.txt and",
                r"C:\A B\x.txt"
            ]
        );
        let widened = check.spaced[2].clone();

        assert!(
            !cached.widen((2, 0), check.origin, Some((0, 5)), widened.clone()),
            "the content changed"
        );
        assert!(
            !cached.widen((1, 1), check.origin, Some((0, 5)), widened.clone()),
            "another line is hovered"
        );
        assert_eq!(texts(&cached), before, "a stale answer changes nothing");

        // The hover on another link, or on none, is left as it is: the
        // widened link takes none of its cells.
        for hovered in [Some((0, 5)), Some((0, 18)), None] {
            let links = crate::links::detect_links(r"C:\A B\x.txt and D:\q.txt");
            let mut fresh = CachedLinks::new((1, 0), links);
            assert!(
                fresh.widen(check.key, check.origin, hovered, widened.clone()),
                "{hovered:?}"
            );
            assert_eq!(texts(&fresh), [r"D:\q.txt", r"C:\A B\x.txt"]);
        }
    }

    #[test]
    fn widen_never_removes_a_hyperlink() {
        let text = r"C:\A B\x.txt";
        let count = text.chars().count();
        let row = crate::links::TerminalRow {
            text: text.to_owned(),
            columns: (0..count)
                .map(|column| u16::try_from(column).unwrap_or(u16::MAX))
                .collect(),
            hyperlinks: (0..count)
                .map(|index| (index >= 5).then(|| "https://example.com".to_owned()))
                .collect(),
            is_wrapped: false,
        };
        let mut links = crate::links::hyperlink_links(&[row], count);
        let path = crate::links::detect_links(text).remove(0);
        let reading = path.spaced.first().cloned();
        assert_eq!(
            reading.as_ref().map(|reading| reading.text.as_str()),
            Some(text),
            "the path's spaced reading runs over the hyperlink"
        );
        let Some(reading) = reading else {
            return;
        };
        let origin = path.segments[0];
        links.push(path);
        let mut cached = CachedLinks::new((1, 0), links);

        assert_eq!(
            cached.spaced_to_check(0, 7),
            Vec::new(),
            "a reading over a hyperlink is never offered"
        );
        assert!(
            !cached.widen((1, 0), origin, Some((0, 7)), reading),
            "a widen never removes a hyperlink"
        );
        let targets: Vec<&str> = cached
            .links
            .iter()
            .map(|link| link.target.as_str())
            .collect();
        assert_eq!(targets, ["https://example.com", r"C:\A"]);
    }

    #[test]
    fn the_paste_log_line_carries_sizes_and_never_the_text() {
        assert_eq!(
            paste_log_line(3, "s1", 5, false, 5),
            "paste#3 session=s1 chars=5 bracketed=false sent_bytes=5"
        );

        let secret = "hunter2";
        let bracketed = term_input::paste_bytes(secret, true);
        assert_eq!(bracketed.len(), 19, "the wrapped paste, got {bracketed:?}");
        let line = paste_log_line(1, "s1", secret.chars().count(), true, bracketed.len());
        assert_eq!(
            line,
            "paste#1 session=s1 chars=7 bracketed=true sent_bytes=19"
        );
        assert!(!line.contains(secret), "never the text, got {line}");
    }

    #[test]
    fn terminal_font_turns_off_ligatures() {
        for weight in crate::fonts::TERMINAL_WEIGHTS {
            let font = terminal_font(gpui::SharedString::from("Cascadia Mono"), weight);
            let tags = font.features.tag_value_list();
            for tag in ["calt", "liga", "clig"] {
                let value = tags
                    .iter()
                    .find(|(t, _)| t.as_ref() == tag)
                    .map(|(_, v)| *v);
                assert_eq!(value, Some(0), "{tag} off at weight {weight}, got {tags:?}");
            }
            assert_eq!(font.weight, gpui::FontWeight(f32::from(weight)));
        }
    }

    #[test]
    fn bold_cells_draw_at_bold_or_the_heavier_base_weight() {
        let span = |flags| crate::term::TextSpan {
            row: 0,
            col: 0,
            text: "ab".to_owned(),
            fg: Rgb { r: 0, g: 0, b: 0 },
            underline_color: None,
            flags,
            cluster: false,
        };
        let drawn = |base: u16, flags| {
            let m = super::Metrics {
                cell_width: gpui::px(8.0),
                line_height: gpui::px(16.0),
                font_size: gpui::px(14.0),
                font: terminal_font(gpui::SharedString::from("Geist Mono"), base),
            };
            super::text_run(&span(flags), &m).font.weight
        };
        assert_eq!(drawn(600, Flags::empty()), gpui::FontWeight(600.0));
        assert_eq!(drawn(600, Flags::BOLD), gpui::FontWeight::BOLD);
        assert_eq!(drawn(400, Flags::BOLD), gpui::FontWeight::BOLD);
        assert_eq!(drawn(700, Flags::empty()), gpui::FontWeight::BOLD);
        assert_eq!(drawn(700, Flags::BOLD), gpui::FontWeight::BOLD);
    }

    #[test]
    fn dots_are_green_for_success_red_for_failure_and_muted_without_a_code() {
        assert_eq!(
            dot_color(ShellStatus::Ok, &UiTheme::CONTRAST),
            gpui::rgb(WAITING)
        );
        assert_eq!(
            dot_color(ShellStatus::Fail, &UiTheme::CONTRAST),
            gpui::rgb(DANGER)
        );
        assert_eq!(
            dot_color(ShellStatus::Unknown, &UiTheme::CONTRAST),
            gpui::rgb(crate::palette::MUTED)
        );
    }

    #[test]
    fn size_gate_waits_for_the_first_measure() {
        let mut gate = SizeGate::default();
        assert!(!gate.set_driving(true), "nothing measured yet");
        assert!(!gate.allows());
        assert_eq!(
            gate.measure(false),
            Some(false),
            "the first measure sends even at the old size"
        );
        assert!(gate.allows());
        assert_eq!(gate.measure(false), None);
        assert!(gate.measure(true).is_some());
    }

    #[test]
    fn size_gate_only_the_driver_sends() {
        let mut gate = SizeGate::default();
        assert_eq!(gate.measure(true), None, "not driving");
        assert!(!gate.allows());
        assert!(
            gate.set_driving(true),
            "taking over sends the measured size"
        );
        assert!(!gate.set_driving(true));
        assert!(!gate.set_driving(false));
        assert_eq!(gate.measure(true), None);
    }

    #[test]
    fn size_gate_a_resize_then_a_change_claims_once() {
        let mut gate = SizeGate::default();
        gate.set_driving(true);
        gate.measure(false);
        gate.mark_resized();
        assert_eq!(gate.measure(true), Some(true), "the resize claims");
        assert_eq!(
            gate.measure(true),
            Some(false),
            "the resize is used up by the change it caused"
        );
    }

    #[test]
    fn size_gate_a_resize_without_a_change_is_dropped() {
        let mut gate = SizeGate::default();
        gate.set_driving(true);
        gate.measure(false);
        gate.mark_resized();
        assert_eq!(gate.measure(false), None, "the size did not change");
        assert_eq!(
            gate.measure(true),
            Some(false),
            "a later change the resize did not cause does not claim"
        );
    }

    #[test]
    fn size_gate_a_change_without_a_resize_does_not_claim() {
        let mut gate = SizeGate::default();
        gate.set_driving(true);
        gate.measure(false);
        assert_eq!(gate.measure(true), Some(false));
    }

    #[test]
    fn focus_claim_survives_a_reconnect_reset_and_is_taken_once() {
        let mut gate = SizeGate::default();
        gate.set_driving(true);
        gate.mark_focus();
        gate.mark_bound();
        gate.reset_for_reconnect();
        assert!(!gate.take_bound(), "a reconnect drops the bind claim");
        assert!(gate.take_focus(), "a reconnect keeps the focus claim");
        assert!(!gate.take_focus(), "the focus claim is taken once");
    }

    #[test]
    fn stopping_driving_drops_the_focus_claim() {
        let mut gate = SizeGate::default();
        gate.set_driving(true);
        gate.mark_focus();
        gate.set_driving(false);
        gate.set_driving(true);
        assert!(
            !gate.take_focus(),
            "a pane that stopped driving claims nothing on taking over again"
        );
    }

    #[test]
    fn size_gate_input_within_five_seconds_claims() {
        let t0 = Instant::now();
        let mut gate = SizeGate::default();
        gate.note_input(t0);
        assert!(gate.claims(t0));
        assert!(gate.claims(t0 + Duration::from_millis(4999)));
        assert!(
            gate.claims(t0 + CLAIM_WINDOW),
            "the window's last instant still claims"
        );
    }

    #[test]
    fn size_gate_without_recent_input_does_not_claim() {
        let t0 = Instant::now();
        let mut gate = SizeGate::default();
        assert!(!gate.claims(t0), "no input yet");
        gate.note_input(t0);
        assert!(
            !gate.claims(t0 + CLAIM_WINDOW + Duration::from_millis(1)),
            "the input is too old"
        );
    }

    #[test]
    fn first_input_after_idle_resends_the_size_with_a_claim() {
        let t0 = Instant::now();
        let mut gate = SizeGate::default();
        assert!(gate.note_input(t0), "the first input ever resends");
        let soon = t0 + Duration::from_secs(1);
        assert!(!gate.note_input(soon), "input within the window does not");
        let later = soon + CLAIM_WINDOW + Duration::from_millis(1);
        assert!(gate.note_input(later), "the first input after idle resends");
        assert!(gate.claims(later), "and the resend claims");
    }

    #[test]
    fn resting_pointer_move_events_do_not_claim() {
        let t0 = Instant::now();
        let mut gate = SizeGate::default();
        let rest = point(px(40.0), px(30.0));
        assert!(
            !gate.note_pointer(rest, t0),
            "the first position only says where the pointer is"
        );
        let t1 = t0 + Duration::from_secs(1);
        assert!(!gate.note_pointer(rest, t1));
        assert!(!gate.claims(t1), "a pointer at rest is no input");
        let t2 = t0 + Duration::from_secs(2);
        assert!(
            gate.note_pointer(point(px(41.0), px(30.0)), t2),
            "a move is input and resends"
        );
        assert!(gate.claims(t2));
    }

    #[test]
    fn second_scrollback_for_the_same_attach_is_ignored() {
        let mut attachment = Attachment::default();
        attach(&mut attachment, "a");
        assert!(accept_scrollback(&mut attachment));
        assert!(!accept_scrollback(&mut attachment));
    }

    #[test]
    fn scrollback_after_reattach_is_accepted() {
        let mut attachment = Attachment::default();
        attach(&mut attachment, "a");
        assert!(accept_scrollback(&mut attachment));
        attachment.take();
        attach(&mut attachment, "b");
        attachment.take();
        attach(&mut attachment, "a");
        assert!(accept_scrollback(&mut attachment));
    }

    #[test]
    fn scrollback_without_an_attachment_is_ignored() {
        let mut attachment = Attachment::default();
        assert!(!accept_scrollback(&mut attachment));
        attach(&mut attachment, "a");
        attachment.take();
        assert!(!accept_scrollback(&mut attachment));
    }

    #[test]
    fn decorations_follow_the_flags() {
        let fg = Rgb {
            r: 0x11,
            g: 0x22,
            b: 0x33,
        };
        let other = Rgb { r: 1, g: 2, b: 3 };

        assert_eq!(
            decorations(Flags::empty(), fg, None),
            (None, None),
            "a plain cell has neither decoration"
        );

        let (underline, strikethrough) = decorations(Flags::UNDERCURL, fg, None);
        assert!(
            underline
                .as_ref()
                .is_some_and(|u| u.wavy && u.thickness == gpui::px(1.0)),
            "a curl is wavy and thin, got {underline:?}"
        );
        assert_eq!(underline.and_then(|u| u.color), Some(to_rgba(fg).into()));
        assert_eq!(strikethrough, None);

        let (underline, _) = decorations(Flags::DOUBLE_UNDERLINE, fg, None);
        assert!(
            underline
                .as_ref()
                .is_some_and(|u| !u.wavy && u.thickness == gpui::px(2.0)),
            "a double underline is a thick plain one, got {underline:?}"
        );

        let (underline, _) = decorations(Flags::DOTTED_UNDERLINE, fg, None);
        assert!(
            underline
                .as_ref()
                .is_some_and(|u| !u.wavy && u.thickness == gpui::px(1.0)),
            "a dotted underline draws plain, got {underline:?}"
        );

        let (underline, strikethrough) = decorations(Flags::STRIKEOUT, fg, None);
        assert_eq!(underline, None);
        let struck: Option<gpui::Hsla> = strikethrough.and_then(|s| s.color);
        assert_eq!(
            struck,
            Some(to_rgba(fg).into()),
            "a struck cell draws in the text colour"
        );

        let (underline, _) = decorations(Flags::UNDERLINE, fg, Some(other));
        let own: Option<gpui::Hsla> = underline.and_then(|u| u.color);
        assert_eq!(
            own,
            Some(to_rgba(other).into()),
            "the cell's own underline colour wins over the text colour"
        );
    }

    #[test]
    fn a_phone_underlines_a_path_in_lilac_and_an_issue_in_periwinkle() {
        use crate::links::LinkKind;
        let t = UiTheme::CONTRAST;
        let cells = vec![
            (0, 0..4, LinkKind::Path),
            (1, 2..8, LinkKind::Issue),
            (2, 0..3, LinkKind::Url),
        ];
        assert_eq!(
            super::underline_cells(cells.clone(), true, &t),
            [
                (0, 0..4, Some(t.lilac)),
                (1, 2..8, Some(t.periwinkle)),
                (2, 0..3, None),
            ],
            "the phone colours a path and an issue; a web address keeps its text's colour"
        );
        assert_eq!(
            super::underline_cells(cells, false, &t),
            [(0, 0..4, None), (1, 2..8, None), (2, 0..3, None)],
            "the desktop keeps every underline in its text's colour"
        );
    }
}
