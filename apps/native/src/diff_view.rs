//! A read-only side-by-side diff: one uniform list whose every item holds a
//! row's old and new halves, so both sides scroll together. Each half has a
//! line-number gutter and its line in the terminal font. With wrap off a long
//! line stays on one row, both halves scroll sideways together, and only the
//! part of a line the text column shows is laid out. With wrap on a long line
//! breaks at the text column's width into segments, one drawn (visual) row
//! each, and the shorter half pads with blank cells; [`WrapLayout`] maps the
//! visual rows to the model's, and everything that is not drawing or
//! scrolling stays in model rows. Tokens take their syntax class's colour
//! once the tab hands the view each side's classes. An overview ruler down
//! the right edge marks where each hunk sits in the whole diff.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Context, DispatchPhase, Div, FocusHandle, HighlightStyle, Hsla, IndentAdjustment,
    KeyDownEvent, LineFragment, ScrollEvent, ScrollStrategy, SharedString, StyledText,
    UniformListScrollHandle, Window, canvas, combine_highlights, div, font, point, prelude::*, px,
    rgb, uniform_list,
};

use crate::diff_model::{DiffModel, Row, RowKind, Side};
use crate::diff_wrap::{Anchor, VisualRow, WrapLayout};
use crate::driver_id::DriverId as _;
use crate::fonts::{self, FontSettings};
use crate::syntax::{Highlighted, TokenClass};
use crate::ui_theme::{UiTheme, theme};

const CURRENT_BAR_WIDTH: f32 = 2.0;
/// The least width of a half's line-number gutter.
const GUTTER_MIN_WIDTH: f32 = 48.0;
/// The space between a gutter's number and its line.
const GUTTER_PAD: f32 = 12.0;
/// The size of a gutter's line numbers.
const GUTTER_TEXT_SIZE: f32 = 11.0;
const DIVIDER_WIDTH: f32 = 1.0;
/// The overview ruler's width, its left border included.
const RULER_WIDTH: f32 = 10.0;
/// How far a ruler marker sits in from the ruler's sides.
const RULER_MARK_INSET: f32 = 2.0;
/// A ruler marker's least height, so a one-row hunk in a long diff shows.
const RULER_MARK_MIN_HEIGHT: f32 = 2.0;
const RULER_MARK_RADIUS: f32 = 2.0;
/// Room past the wrap width for the rounding of a line's summed advances, so
/// a line of exactly the width's characters stays whole.
const WRAP_SLACK: f32 = 0.1;
/// The share of a row a scroll may fall short of the row it is flush with,
/// for the rounding of its pixels.
const ROW_SLACK: f32 = 0.01;

/// What a hunk changes, as its overview-ruler marker shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HunkKind {
    /// Lines both removed and added.
    Mixed,
    /// Only added lines.
    Insert,
    /// Only removed lines.
    Delete,
}

impl HunkKind {
    /// The kind of a hunk made of `rows`; `None` when none of them changes.
    fn of(rows: &[Row]) -> Option<Self> {
        let removes = rows
            .iter()
            .any(|row| matches!(row.kind, RowKind::Delete | RowKind::Modify));
        let adds = rows
            .iter()
            .any(|row| matches!(row.kind, RowKind::Insert | RowKind::Modify));
        match (removes, adds) {
            (true, true) => Some(Self::Mixed),
            (false, true) => Some(Self::Insert),
            (true, false) => Some(Self::Delete),
            (false, false) => None,
        }
    }

    /// The marker's colour under `t`, as `0xRRGGBB`.
    fn color(self, t: &UiTheme) -> u32 {
        match self {
            Self::Mixed => t.ochre,
            Self::Insert => t.waiting,
            Self::Delete => t.diff_delete,
        }
    }
}

/// One hunk's marker on the overview ruler, in pixels from the ruler's top.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RulerMark {
    top: f32,
    height: f32,
    kind: HunkKind,
}

/// The overview ruler's markers for `model`'s hunks on a ruler `height`
/// pixels tall. Each sits at its first row's share of all the visual rows
/// `layout` gives and is as tall as its rows' share, but at least
/// [`RULER_MARK_MIN_HEIGHT`] and never past the ruler's foot. None for an
/// empty diff or a ruler not yet laid out.
fn ruler_marks(model: &DiffModel, layout: &WrapLayout, height: f32) -> Vec<RulerMark> {
    let rows = model.rows();
    if rows.is_empty() || height <= 0.0 {
        return Vec::new();
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a diff's row count is far below f32's exact range"
    )]
    let row_height = height / layout.visual_rows() as f32;
    model
        .hunks()
        .iter()
        .filter_map(|hunk| {
            let kind = HunkKind::of(rows.get(hunk.clone())?)?;
            let drawn = layout.visual_range(hunk);
            #[expect(
                clippy::cast_precision_loss,
                reason = "a diff's row count is far below f32's exact range"
            )]
            let (start, len) = (drawn.start as f32, drawn.len() as f32);
            let mark_height = (len * row_height).max(RULER_MARK_MIN_HEIGHT);
            let top = (start * row_height).min(height - mark_height).max(0.0);
            Some(RulerMark {
                top,
                height: mark_height,
                kind,
            })
        })
        .collect()
}

/// Where [`DiffView::go`] moves the current hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    First,
    Prev,
    Next,
    Last,
}

/// The font the rows draw in, resolved once.
#[derive(Debug, Clone)]
struct Metrics {
    family: SharedString,
    char_width: f32,
    line_height: f32,
    /// The advance of one digit of a gutter's line number, drawn in the
    /// same family at [`GUTTER_TEXT_SIZE`].
    gutter_digit_width: f32,
}

/// The width of a half's line-number gutter for line numbers of `digits`
/// digits: room for them in the gutter's text and the pad after them, but
/// at least [`GUTTER_MIN_WIDTH`].
fn gutter_width(digits: usize, metrics: &Metrics) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a line number has a handful of digits"
    )]
    let digits = digits as f32;
    (digits * metrics.gutter_digit_width + GUTTER_PAD).max(GUTTER_MIN_WIDTH)
}

/// Which side of a row a half draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Half {
    Old,
    New,
}

/// The character columns every line shows in a frame: `len` of them from
/// `start`, drawn `shift` pixels left of the text column's edge.
#[derive(Debug, Clone, Copy)]
struct Columns {
    start: usize,
    len: usize,
    shift: f32,
}

impl Columns {
    /// The columns a text column scrolled `h_offset` pixels right shows,
    /// for a text column no wider than `max_width`.
    fn new(h_offset: f32, max_width: f32, char_width: f32) -> Self {
        let char_width = char_width.max(1.0);
        let start = (h_offset / char_width).floor().max(0.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "both are non-negative column counts far below usize::MAX"
        )]
        let (first, len) = (
            start as usize,
            (max_width / char_width).ceil().max(0.0) as usize + 2,
        );
        Self {
            start: first,
            len,
            shift: h_offset - start * char_width,
        }
    }
}

/// The model rows the list drew last.
#[derive(Debug, Clone, Default)]
struct DrawnRows {
    /// Every one with a segment drawn.
    rows: Range<usize>,
    /// The first one whose first segment is not above the drawn rows.
    first_start: usize,
}

/// A side-by-side view of a [`DiffModel`].
pub struct DiffView {
    model: DiffModel,
    font: FontSettings,
    metrics: Option<Metrics>,
    scroll: UniformListScrollHandle,
    /// Whether a line longer than its text column breaks into rows.
    wrap: bool,
    /// The visual rows of the model's rows: the list's items.
    layout: WrapLayout,
    /// The text column's width in characters `layout` breaks lines at;
    /// `None` when it breaks none.
    wrapped_at: Option<usize>,
    /// The place kept on top when the layout or the model changes: where the
    /// top row was after the last scroll or jump. A layout that clamps the
    /// list short of it leaves it; a new model takes what was drawn instead.
    /// Its row may be past the model's last one, which draws as the foot.
    anchor: Anchor,
    /// How far down the anchor's row the viewport's top edge was, in pixels.
    anchor_offset: f32,
    /// Whether a scroll, a jump or, once a new model comes, the list's clamp
    /// moved the rows since `anchor` was taken.
    /// A wheel while `replaced` is set does not count: the next draw undoes it.
    moved: bool,
    /// Whether the model was replaced since the last draw. Until that draw the
    /// scroll still stands in the old model's rows, so `anchor` alone says
    /// what is on top.
    replaced: bool,
    /// The hunk the next draw scrolls to.
    jump: Option<usize>,
    /// How far both halves' text is scrolled right, in pixels.
    h_offset: f32,
    /// The hunk the change keys last moved to.
    current: Option<usize>,
    focus: FocusHandle,
    /// The visual rows the list drew last.
    rendered: Range<usize>,
    /// The model rows among them.
    drawn: DrawnRows,
    /// The text each half of the rows the list drew last shows.
    shown: Vec<(Option<SharedString>, Option<SharedString>)>,
    /// The width of one half's text column, in pixels, recorded at paint.
    column_width: Rc<Cell<f32>>,
    /// The overview ruler's height, in pixels, recorded at paint.
    ruler_height: Rc<Cell<f32>>,
    /// The digits of the largest line number.
    gutter_digits: usize,
    /// The characters of the longest line on either side.
    longest_line: usize,
    /// Each side's syntax classes by line, when they have landed.
    old_syntax: Option<Arc<Highlighted>>,
    new_syntax: Option<Arc<Highlighted>>,
    /// The theme the rows draw in, read again at each render.
    theme: UiTheme,
    /// Each token class's colour under `theme`, in [`TokenClass::ALL`]
    /// order.
    class_colors: [Hsla; 6],
}

/// Each token class's colour under `t`, in [`TokenClass::ALL`] order.
fn class_colors(t: &UiTheme) -> [Hsla; 6] {
    TokenClass::ALL.map(|class| Hsla::from(rgb(class.color(t))))
}

impl DiffView {
    /// A view of `model` in `font`, the app's terminal font.
    pub fn new(model: DiffModel, font: FontSettings, cx: &mut Context<Self>) -> Self {
        let (gutter_digits, longest_line) = measure(&model);
        let t = theme(cx);
        let layout = WrapLayout::identity(model.rows().len());
        Self {
            model,
            font: font.normalized(),
            metrics: None,
            scroll: UniformListScrollHandle::new(),
            wrap: false,
            layout,
            wrapped_at: None,
            anchor: Anchor::row(0),
            anchor_offset: 0.0,
            moved: false,
            replaced: false,
            jump: None,
            h_offset: 0.0,
            current: None,
            focus: cx.focus_handle(),
            rendered: 0..0,
            drawn: DrawnRows::default(),
            shown: Vec::new(),
            column_width: Rc::new(Cell::new(0.0)),
            ruler_height: Rc::new(Cell::new(0.0)),
            gutter_digits,
            longest_line,
            old_syntax: None,
            new_syntax: None,
            theme: t,
            class_colors: class_colors(&t),
        }
    }

    /// Colours the sides' lines by the syntax classes `old` and `new` give
    /// them, line 1 first; `None` leaves a side uncoloured. The scroll and
    /// the current hunk stay.
    pub fn set_syntax(
        &mut self,
        old: Option<Arc<Highlighted>>,
        new: Option<Arc<Highlighted>>,
        cx: &mut Context<Self>,
    ) {
        self.old_syntax = old;
        self.new_syntax = new;
        cx.notify();
    }

    /// The syntax colours of row `row`'s `half`: byte ranges into its whole
    /// line and the colour each is drawn in. None for a filler half or an
    /// uncoloured side.
    #[must_use]
    pub fn syntax_colors(&self, row: usize, half: Half) -> Vec<(Range<usize>, Hsla)> {
        let Some(side) = self
            .model
            .rows()
            .get(row)
            .and_then(|row| side_of(row, half))
        else {
            return Vec::new();
        };
        self.line_syntax(side, half)
            .iter()
            .map(|(range, class)| (range.clone(), self.class_colors[class.index()]))
            .collect()
    }

    /// The syntax classes of `side`'s line on `half`.
    fn line_syntax(&self, side: &Side, half: Half) -> &[(Range<usize>, TokenClass)] {
        let lines = match half {
            Half::Old => self.old_syntax.as_deref(),
            Half::New => self.new_syntax.as_deref(),
        };
        usize::try_from(side.line_no)
            .ok()
            .and_then(|line_no| line_no.checked_sub(1))
            .and_then(|index| lines?.get(index))
            .map_or(&[], Vec::as_slice)
    }

    /// Shows `model` in place of the current one, with no hunk current. The
    /// place on top stays there: the same model row, at the segment holding
    /// the same byte of its line and scrolled as far into it. That is the
    /// place last drawn, where the list was clamped short of the one kept.
    /// With too few rows for it the list draws its foot, and a model that
    /// comes before that draw still finds the place.
    pub fn set_model(&mut self, model: DiffModel, cx: &mut Context<Self>) {
        // The scroll stands in the old layout's rows until the next draw, so
        // the place is taken before that layout goes, and only once.
        if !self.replaced {
            self.moved |= self.clamped();
            self.take_anchor();
        }
        (self.gutter_digits, self.longest_line) = measure(&model);
        let rows = model.rows().len();
        self.model = model;
        self.layout = WrapLayout::identity(rows);
        self.wrapped_at = None;
        self.replaced = true;
        self.jump = None;
        self.current = None;
        self.drop_pending_scroll();
        cx.notify();
    }

    /// Breaks the lines longer than their text column into rows, or leaves
    /// each on one row that scrolls sideways. The line on top stays there.
    pub fn set_wrap(&mut self, wrap: bool, cx: &mut Context<Self>) {
        if self.wrap != wrap {
            self.wrap = wrap;
            self.h_offset = 0.0;
            cx.notify();
        }
    }

    /// How many rows the list holds: the model's, and one more for every
    /// break the longer side of a row wraps at.
    #[must_use]
    pub fn visual_rows(&self) -> usize {
        self.layout.visual_rows()
    }

    /// Forgets a scroll the list has not acted on yet, for a later one to
    /// take its place.
    fn drop_pending_scroll(&self) {
        self.scroll.0.borrow_mut().deferred_scroll_to_item = None;
    }

    /// The text column's width in whole characters, the width lines wrap at;
    /// `None` with wrap off, and before the first draw measured the column.
    fn wrap_columns(&self, metrics: &Metrics) -> Option<usize> {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a non-negative column count far below usize::MAX"
        )]
        let columns = (self.column_width.get() / metrics.char_width.max(1.0))
            .floor()
            .max(0.0) as usize;
        (self.wrap && columns > 0).then_some(columns)
    }

    /// Takes the row on top as the place to keep, once a scroll or a jump
    /// has moved it there.
    fn take_anchor(&mut self) {
        if std::mem::take(&mut self.moved) {
            let top = self.top_row();
            self.anchor = self.layout.anchor_at(top);
            self.anchor_offset = (self.scroll_top() - self.row_top(top)).max(0.0);
        }
    }

    /// How far down the list is scrolled with the anchor's place on top, in
    /// pixels; the foot of the rows for one past the last.
    fn anchor_top(&self) -> f32 {
        self.row_top(self.layout.visual_of(self.anchor)) + self.anchor_offset
    }

    /// Whether the list, as last drawn, had too few rows to put the anchor's
    /// place on top.
    fn clamped(&self) -> bool {
        self.anchor.row >= self.model.rows().len()
            || self.scroll_top() + ROW_SLACK * self.row_height() < self.anchor_top()
    }

    /// Scrolls to where the anchor was taken: its row on top, as far into it
    /// as then. The list clamps it to the rows it draws next.
    fn scroll_to_anchor(&self) {
        self.drop_pending_scroll();
        let top = self.anchor_top();
        let handle = &self.scroll.0.borrow().base_handle;
        handle.set_offset(point(handle.offset().x, px(-top)));
    }

    /// Lays the rows out for this draw, when the model, the wrap setting or
    /// the text column's width in characters changed since the last, and
    /// scrolls to what a jump asked for or to the place kept on top. A scroll
    /// waiting on the list's handle wins over both.
    fn place_rows(&mut self, metrics: &Metrics, cx: &App) {
        self.take_anchor();
        let waiting = self
            .scroll
            .0
            .borrow()
            .deferred_scroll_to_item
            .map(|scroll| scroll.item_index);
        let columns = self.wrap_columns(metrics);
        let rebuild = self.wrapped_at != columns;
        if rebuild {
            if let Some(visual) = waiting {
                self.anchor = self.layout.anchor_at(visual);
                self.anchor_offset = 0.0;
            }
            self.layout = match columns {
                Some(columns) => wrap_model(&self.model, columns, metrics, self.font.size, cx),
                None => WrapLayout::identity(self.model.rows().len()),
            };
            self.wrapped_at = columns;
        }
        let replaced = std::mem::take(&mut self.replaced);
        let jump = self.jump.take().filter(|_| waiting.is_none());
        if let Some(hunk) = jump {
            self.scroll_to_hunk(hunk);
            self.moved = true;
        } else if rebuild || (replaced && waiting.is_none()) {
            self.scroll_to_anchor();
        } else if waiting.is_some() {
            self.moved = true;
        }
    }

    /// The height the list draws a row at, in pixels: the font's line height
    /// snapped to the display's pixels, or as it is before the first draw.
    fn row_height(&self) -> f32 {
        let drawn = self.scroll.0.borrow().base_handle.bounds_for_item(0);
        drawn
            .map(|row| row.size.height / px(1.0))
            .filter(|height| *height > 0.0)
            .or_else(|| self.metrics.as_ref().map(|m| m.line_height))
            .unwrap_or(16.0)
            .max(1.0)
    }

    /// Where visual row `visual` starts, in pixels below the first one.
    fn row_top(&self, visual: usize) -> f32 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a diff's row count is far below f32's exact range"
        )]
        let rows = visual as f32;
        rows * self.row_height()
    }

    /// The visual row at the top of the viewport.
    fn top_row(&self) -> usize {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a non-negative row index far below usize::MAX"
        )]
        let row = (self.scroll_top() / self.row_height() + ROW_SLACK)
            .floor()
            .max(0.0) as usize;
        row
    }

    #[must_use]
    pub fn model(&self) -> &DiffModel {
        &self.model
    }

    #[must_use]
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The list's scroll handle.
    #[must_use]
    pub fn scroll_handle(&self) -> &UniformListScrollHandle {
        &self.scroll
    }

    /// How far the list is scrolled down, in pixels.
    #[must_use]
    pub fn scroll_top(&self) -> f32 {
        -(self.scroll.0.borrow().base_handle.offset().y / px(1.0))
    }

    /// How far the lines are scrolled right, in pixels.
    #[must_use]
    pub fn h_offset(&self) -> f32 {
        self.h_offset
    }

    /// The character columns a half's text column shows, the partly shown
    /// ones included.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "both are non-negative column counts far below usize::MAX"
    )]
    pub fn visible_columns(&self) -> Range<usize> {
        let char_width = self.char_width().max(1.0);
        let start = (self.h_offset / char_width).floor().max(0.0);
        let end = ((self.h_offset + self.column_width.get()) / char_width)
            .ceil()
            .max(0.0);
        start as usize..end as usize
    }

    /// The hunk the change keys last moved to.
    #[must_use]
    pub fn current_hunk(&self) -> Option<usize> {
        self.current
    }

    /// The visual rows the list drew last: the model's rows with wrap off.
    #[must_use]
    pub fn rendered_rows(&self) -> Range<usize> {
        self.rendered.clone()
    }

    /// The (old, new) text of the visual rows the list drew last: the part of
    /// each line the text column's scroll position covers, or with wrap on the
    /// row's segment of it, empty past the line's last one. A filler half has
    /// none.
    #[must_use]
    pub fn shown_text(&self) -> &[(Option<SharedString>, Option<SharedString>)] {
        &self.shown
    }

    /// The (old, new) line numbers of the visual rows the list drew last; a
    /// filler half has none, nor has a wrapped line's second or later row.
    #[must_use]
    pub fn shown_line_numbers(&self) -> Vec<(Option<u32>, Option<u32>)> {
        self.rendered
            .clone()
            .filter_map(|visual| {
                let at = self.layout.locate(visual)?;
                let row = self.model.rows().get(at.row)?;
                let number = |side: &Option<Side>| {
                    side.as_ref()
                        .filter(|_| at.segment == 0)
                        .map(|side| side.line_no)
                };
                Some((number(&row.left), number(&row.right)))
            })
            .collect()
    }

    /// Moves the current hunk and scrolls it into view: a hunk that fits the
    /// viewport has its middle row centred, a taller one its first row at
    /// the top. Next and previous wrap; see [`Self::step`] for where they
    /// start from.
    pub fn go(&mut self, nav: Nav, cx: &mut Context<Self>) {
        let target = match nav {
            Nav::First => self.model.first_hunk(),
            Nav::Last => self.model.last_hunk(),
            Nav::Next | Nav::Prev => self.step(nav),
        };
        let Some(hunk) = target else {
            return;
        };
        self.current = Some(hunk);
        // The next draw scrolls, once it has laid the rows out.
        self.jump = Some(hunk);
        self.drop_pending_scroll();
        cx.notify();
    }

    /// Scrolls to hunk `hunk` as [`Self::go`] describes, in visual rows.
    fn scroll_to_hunk(&self, hunk: usize) {
        let Some(rows) = self.model.hunks().get(hunk) else {
            return;
        };
        let rows = self.layout.visual_range(rows);
        if rows.len() <= self.viewport_rows() {
            let middle = rows.start + rows.len() / 2;
            self.scroll
                .scroll_to_item_strict(middle, ScrollStrategy::Center);
        } else {
            self.scroll
                .scroll_to_item_strict(rows.start, ScrollStrategy::Top);
        }
    }

    /// The hunk Next or Prev moves to. From the current hunk while any of
    /// its rows is drawn; otherwise Next goes to the first hunk starting at
    /// or below the first drawn row and Prev to the last one starting above
    /// it. Both wrap.
    fn step(&self, nav: Nav) -> Option<usize> {
        let hunks = self.model.hunks();
        let drawn = &self.drawn.rows;
        let above = self.drawn.first_start;
        let current = self
            .current
            .and_then(|hunk| hunks.get(hunk))
            .filter(|hunk| hunk.start < drawn.end && drawn.start < hunk.end);
        match (nav, current) {
            (Nav::Prev, Some(hunk)) => self.model.prev_hunk(hunk.start),
            (Nav::Prev, None) => self.model.prev_hunk(above),
            (_, Some(hunk)) => self.model.next_hunk(hunk.start),
            (_, None) => hunks
                .iter()
                .position(|hunk| hunk.start >= above)
                .or_else(|| self.model.first_hunk()),
        }
    }

    /// How many whole rows the list's viewport holds; none before the
    /// first draw.
    fn viewport_rows(&self) -> usize {
        let height = self.scroll.0.borrow().base_handle.bounds().size.height / px(1.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a non-negative row count far below usize::MAX"
        )]
        let rows = (height / self.row_height()).floor().max(0.0) as usize;
        rows
    }

    /// F7 goes to the next change and Shift+F7 to the previous one.
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let mods = ks.modifiers;
        if ks.key != "f7" || mods.control || mods.alt || mods.platform {
            return;
        }
        self.go(if mods.shift { Nav::Prev } else { Nav::Next }, cx);
        cx.stop_propagation();
    }

    /// Shift+wheel, and a wheel's sideways part, scroll the lines sideways,
    /// which with wrap on have nowhere to go.
    /// A sideways-only or Shift event stops here, so the list does not turn
    /// it into a vertical scroll.
    fn on_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let line_height = px(self.metrics.as_ref().map_or(16.0, |m| m.line_height));
        let delta = event.delta.pixel_delta(
            line_height,
            self.scroll.0.borrow().base_handle.bounds().size,
        );
        let sideways_only = delta.y == px(0.0);
        let shift = event.modifiers.shift;
        let dx = if shift && delta.x == px(0.0) {
            delta.y
        } else {
            delta.x
        };
        if dx != px(0.0) {
            let max = self.max_h_offset();
            self.h_offset = (self.h_offset - dx / px(1.0)).clamp(0.0, max);
            cx.notify();
        }
        if shift || sideways_only {
            cx.stop_propagation();
        } else if !self.replaced {
            self.moved = true;
        }
    }

    /// The width of one character, before the first draw a guess.
    fn char_width(&self) -> f32 {
        self.metrics.as_ref().map_or(8.0, |m| m.char_width)
    }

    /// The farthest the lines scroll right: far enough that the longest
    /// line's last character reaches the text column's right edge, and not
    /// at all when every line fits or wraps.
    fn max_h_offset(&self) -> f32 {
        if self.wrap {
            return 0.0;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "a line's character count is far below f32's exact range"
        )]
        let chars = self.longest_line as f32;
        (chars * self.char_width() - self.column_width.get()).max(0.0)
    }

    /// The width of a half's line-number gutter, for the largest line
    /// number; see [`gutter_width`].
    fn gutter_width(&self, metrics: &Metrics) -> f32 {
        gutter_width(self.gutter_digits, metrics)
    }

    /// The overview ruler down the right edge, a marker for each hunk.
    fn ruler(&self, t: &UiTheme) -> Div {
        let marks = ruler_marks(&self.model, &self.layout, self.ruler_height.get());
        div()
            .driver_id(|| "diff-ruler".to_owned())
            .relative()
            .flex_none()
            .w(px(RULER_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(rgb(t.line))
            .children(marks.into_iter().enumerate().map(|(index, mark)| {
                div()
                    .driver_id(move || format!("diff-ruler-mark-{index}"))
                    .absolute()
                    .left(px(RULER_MARK_INSET))
                    .right(px(RULER_MARK_INSET))
                    .top(px(mark.top))
                    .h(px(mark.height))
                    .rounded(px(RULER_MARK_RADIUS))
                    .bg(rgb(mark.kind.color(t)))
            }))
    }

    /// The font metrics, resolved on the first draw.
    fn metrics(&mut self, window: &Window) -> Metrics {
        if let Some(metrics) = &self.metrics {
            return metrics.clone();
        }
        let text = window.text_system();
        let available = fonts::available_families(text);
        let family = fonts::resolve_family(self.font.family.as_deref(), &available);
        let font_id = text.resolve_font(&font(family.clone()));
        let size = px(self.font.size);
        let char_width = text
            .advance(font_id, size, 'm')
            .map_or(self.font.size * 0.6, |s| s.width / px(1.0));
        let gutter_digit_width = text
            .advance(font_id, px(GUTTER_TEXT_SIZE), '0')
            .map_or(GUTTER_TEXT_SIZE * 0.6, |s| s.width / px(1.0));
        let ascent = text.ascent(font_id, size) / px(1.0);
        let descent = text.descent(font_id, size) / px(1.0);
        let metrics = Metrics {
            family,
            char_width,
            line_height: fonts::line_height(ascent, descent, self.font.size),
            gutter_digit_width,
        };
        self.metrics = Some(metrics.clone());
        metrics
    }

    /// The model rows the visual rows `range` show.
    fn drawn_rows(&self, range: &Range<usize>) -> DrawnRows {
        let last = range
            .end
            .checked_sub(1)
            .and_then(|last| self.layout.locate(last));
        let (Some(first), Some(last)) = (self.layout.locate(range.start), last) else {
            return DrawnRows::default();
        };
        DrawnRows {
            rows: first.row..last.row + 1,
            first_start: first.row + usize::from(first.segment > 0),
        }
    }

    /// The visual rows `range` in a window `viewport_width` pixels wide, which no
    /// text column is wider than.
    fn render_rows(&mut self, range: Range<usize>, viewport_width: f32) -> Vec<Div> {
        let t = self.theme;
        self.rendered = range.clone();
        self.drawn = self.drawn_rows(&range);
        let Some(metrics) = self.metrics.clone() else {
            self.shown.clear();
            return Vec::new();
        };
        let columns = Columns::new(self.h_offset, viewport_width, metrics.char_width);
        let mut shown = Vec::with_capacity(range.len());
        let rows: Vec<Div> = range
            .filter_map(|visual| {
                let at = self.layout.locate(visual)?;
                Some((at, self.model.rows().get(at.row)?))
            })
            .map(|(at, row)| {
                let current = self
                    .current
                    .and_then(|hunk| self.model.hunks().get(hunk))
                    .is_some_and(|hunk| hunk.contains(&at.row));
                let (old, old_text) = self.half(at, row, Half::Old, columns, &metrics);
                let (new, new_text) = self.half(at, row, Half::New, columns, &metrics);
                shown.push((old_text, new_text));
                div()
                    .w_full()
                    .h(px(metrics.line_height))
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .w(px(CURRENT_BAR_WIDTH))
                            .h_full()
                            .flex_none()
                            .when(current, |bar| bar.bg(rgb(t.accent))),
                    )
                    .child(old)
                    .child(
                        div()
                            .w(px(DIVIDER_WIDTH))
                            .h_full()
                            .flex_none()
                            .bg(rgb(t.line)),
                    )
                    .child(new)
            })
            .collect();
        self.shown = shown;
        rows
    }

    /// The bytes of `half`'s line `text` that visual row `at` shows: the
    /// row's segment of a wrapped line, else what `columns` covers; `None`
    /// past the line's last segment.
    fn shown_bytes(
        &self,
        at: VisualRow,
        half: Half,
        text: &str,
        columns: Columns,
    ) -> Option<Range<usize>> {
        let segment = self.layout.segment(at, half, text.len())?;
        Some(if self.wrapped_at.is_some() {
            segment
        } else {
            visible_range(text, columns.start, columns.len)
        })
    }

    /// One half of visual row `at`, which shows `row`: its gutter and the
    /// part of its line [`Self::shown_bytes`] gives, blank in the row's own
    /// tint past the line's last segment, or a filler; and the text it shows.
    fn half(
        &self,
        at: VisualRow,
        row: &Row,
        half: Half,
        columns: Columns,
        metrics: &Metrics,
    ) -> (Div, Option<SharedString>) {
        let t = &self.theme;
        let cell = div().flex_1().min_w(px(0.0)).h_full().flex().flex_row();
        let Some(side) = side_of(row, half) else {
            return (cell.bg(wash(t.diff_filler, t.diff_filler_alpha)), None);
        };
        let changed = row.kind != RowKind::Equal;
        let (line_text, hue, line_alpha) = match half {
            Half::Old => (
                self.model.old_text(side),
                t.diff_delete,
                t.diff_delete_wash_alpha,
            ),
            Half::New => (
                self.model.new_text(side),
                t.waiting,
                t.diff_insert_wash_alpha,
            ),
        };
        let cell = cell.when(changed, |cell| cell.bg(wash(hue, line_alpha)));
        let Some(shown) = self.shown_bytes(at, half, line_text, columns) else {
            return (cell, Some(SharedString::default()));
        };
        let words = self.model.inline(at.row).map(|spans| match half {
            Half::Old => spans.left.as_slice(),
            Half::New => spans.right.as_slice(),
        });
        let word_style = HighlightStyle {
            background_color: Some(Hsla::from(wash(hue, t.diff_word_wash_alpha))),
            ..HighlightStyle::default()
        };
        let words = words
            .unwrap_or_default()
            .iter()
            .filter_map(|span| clip(line_text, &shown, span))
            .map(|range| (range, word_style));
        let classes = self
            .line_syntax(side, half)
            .iter()
            .filter_map(|(span, class)| {
                let style = HighlightStyle {
                    color: Some(self.class_colors[class.index()]),
                    ..HighlightStyle::default()
                };
                Some((clip(line_text, &shown, span)?, style))
            })
            .collect::<Vec<_>>();
        let text = SharedString::from(line_text.get(shown.clone()).unwrap_or_default().to_owned());
        let line =
            StyledText::new(text.clone()).with_highlights(combine_highlights(classes, words));
        let cell = cell
            .child(
                div()
                    .w(px(self.gutter_width(metrics)))
                    .h_full()
                    .flex_none()
                    .pr(px(GUTTER_PAD))
                    .text_right()
                    .text_size(px(GUTTER_TEXT_SIZE))
                    .text_color(rgb(t.subtle))
                    .when(at.segment == 0, |gutter| {
                        gutter.child(side.line_no.to_string())
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .relative()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(-columns.shift))
                            .whitespace_nowrap()
                            .child(line),
                    ),
            );
        (cell, Some(text))
    }
}

/// Whether `line` fits `columns` characters without measuring it: printable
/// ASCII, each character one column wide.
fn fits_unmeasured(line: &str, columns: usize) -> bool {
    line.len() <= columns && line.bytes().all(|byte| matches!(byte, b' '..=b'~'))
}

/// `model`'s rows with every line wider than `columns` characters of the
/// rows' font at `size` broken, at a word where one ends in reach. The width
/// is the whole characters', not the text column's, so the same count always
/// breaks a line at the same places.
fn wrap_model(
    model: &DiffModel,
    columns: usize,
    metrics: &Metrics,
    size: f32,
    cx: &App,
) -> WrapLayout {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a column count is far below f32's exact range"
    )]
    let width = px(columns as f32 * metrics.char_width + WRAP_SLACK);
    let drawn_in = gpui::Font {
        weight: fonts::mono_weight(),
        ..font(metrics.family.clone())
    };
    let mut wrapper = cx.text_system().line_wrapper(drawn_in, px(size));
    WrapLayout::wrapped(model.rows().len(), |row, half| {
        let side = model.rows().get(row).and_then(|row| side_of(row, half));
        let line = match (side, half) {
            (None, _) => return Vec::new(),
            (Some(side), Half::Old) => model.old_text(side),
            (Some(side), Half::New) => model.new_text(side),
        };
        if fits_unmeasured(line, columns) {
            return Vec::new();
        }
        wrapper
            .wrap_line(
                &[LineFragment::text(line)],
                width,
                IndentAdjustment::NoIndent,
            )
            .map(|boundary| boundary.ix)
            .collect()
    })
}

/// The digits of `model`'s largest line number, and the characters of its
/// longest line on either side.
fn measure(model: &DiffModel) -> (usize, usize) {
    let (mut largest, mut longest) = (0, 0);
    for row in model.rows() {
        for (side, text) in [
            (
                row.left.as_ref(),
                row.left.as_ref().map(|s| model.old_text(s)),
            ),
            (
                row.right.as_ref(),
                row.right.as_ref().map(|s| model.new_text(s)),
            ),
        ] {
            largest = largest.max(side.map_or(0, |s| s.line_no));
            longest = longest.max(text.map_or(0, |t| t.chars().count()));
        }
    }
    (largest.max(1).to_string().len(), longest)
}

/// The side of `row` that `half` draws; `None` for a filler.
fn side_of(row: &Row, half: Half) -> Option<&Side> {
    match half {
        Half::Old => row.left.as_ref(),
        Half::New => row.right.as_ref(),
    }
}

/// The bytes of `text` that its `len` characters from character `start`
/// cover, on character boundaries.
fn visible_range(text: &str, start: usize, len: usize) -> Range<usize> {
    let from = text
        .char_indices()
        .nth(start)
        .map_or(text.len(), |(at, _)| at);
    let rest = text.get(from..).unwrap_or_default();
    let to = from
        + rest
            .char_indices()
            .nth(len)
            .map_or(rest.len(), |(at, _)| at);
    from..to
}

/// `span`, a byte range into `text`, clipped to `shown` and rebased onto
/// it; `None` when it lies wholly outside. The result stays on character
/// boundaries, widened to them when `span` is not.
fn clip(text: &str, shown: &Range<usize>, span: &Range<usize>) -> Option<Range<usize>> {
    let mut span_start = span.start.max(shown.start);
    let mut span_end = span.end.min(shown.end);
    if span_start >= span_end {
        return None;
    }
    while !text.is_char_boundary(span_start) {
        span_start -= 1;
    }
    while !text.is_char_boundary(span_end) {
        span_end += 1;
    }
    Some(span_start - shown.start..span_end - shown.start)
}

/// The `0xRRGGBB` `color` at `alpha`, as a gpui colour.
pub(crate) fn wash(color: u32, alpha: f32) -> gpui::Rgba {
    gpui::Rgba {
        a: alpha,
        ..rgb(color)
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if t != self.theme {
            self.theme = t;
            self.class_colors = class_colors(&t);
        }
        let metrics = self.metrics(window);
        self.place_rows(&metrics, cx);
        // A wider window since the last wheel may leave less to scroll.
        self.h_offset = self.h_offset.min(self.max_h_offset());
        let view = cx.entity();
        let list = uniform_list(
            "diff-rows",
            self.layout.visual_rows(),
            cx.processor(|this, range, window: &mut Window, _cx| {
                this.render_rows(range, window.viewport_size().width / px(1.0))
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let gutter = self.gutter_width(&metrics);
        let column_width = self.column_width.clone();
        let ruler_height = self.ruler_height.clone();
        // Registered in the capture phase, so a Shift+wheel reaches this
        // view before the list turns it into a vertical scroll. Painting it
        // records the width of a half's text column, which bounds how far
        // the lines scroll sideways or says where they wrap, and the ruler's height, which places
        // its markers; a change to either redraws the view, so its render
        // clamps the scroll and moves the markers. gpui drops a notify sent
        // while a frame is drawn, so the redraw is deferred past it.
        let wheel = canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                let fixed = CURRENT_BAR_WIDTH + DIVIDER_WIDTH + RULER_WIDTH;
                let half = (bounds.size.width / px(1.0) - fixed) / 2.0;
                let width = (half - gutter).max(0.0);
                let height = bounds.size.height / px(1.0);
                let resized = (column_width.get() - width).abs() > f32::EPSILON
                    || (ruler_height.get() - height).abs() > f32::EPSILON;
                if resized {
                    column_width.set(width);
                    ruler_height.set(height);
                    let redraw = view.clone();
                    cx.defer(move |cx| redraw.update(cx, |_, cx| cx.notify()));
                }
                // The list has placed its rows, so a jump's are on screen.
                view.update(cx, |this, _| this.take_anchor());
                window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && bounds.contains(&event.position) {
                        view.update(cx, |this, cx| this.on_wheel(event, cx));
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .id("diff-view")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(crate::appearance::packed(t.terminal.bg)))
            .text_color(rgb(t.text))
            .font_family(metrics.family)
            .font_weight(crate::fonts::mono_weight())
            .text_size(px(self.font.size))
            .line_height(px(metrics.line_height))
            .child(div().flex_1().min_w(px(0.0)).h_full().child(list))
            .child(self.ruler(&theme(cx)))
            .child(wheel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono font's metrics at `size` px: a 0.6 em advance, as the
    /// gutter's text has at [`GUTTER_TEXT_SIZE`].
    fn mono(size: f32) -> Metrics {
        Metrics {
            family: SharedString::from(fonts::DEFAULT_FAMILY),
            char_width: size * 0.6,
            line_height: size * 1.3,
            gutter_digit_width: GUTTER_TEXT_SIZE * 0.6,
        }
    }

    #[test]
    fn the_gutter_fits_its_digits_at_the_gutter_size_under_a_small_terminal_font() {
        let small = mono(10.0);
        let needed = 6.0 * small.gutter_digit_width + GUTTER_PAD;
        let width = gutter_width(6, &small);
        assert!(
            width >= needed,
            "six 11 px digits and the pad need {needed}, got {width}"
        );
    }

    #[test]
    fn the_gutter_follows_its_own_text_not_the_terminal_font() {
        assert!(
            (gutter_width(3, &mono(24.0)) - GUTTER_MIN_WIDTH).abs() < f32::EPSILON,
            "a large terminal font leaves three digits at the least width"
        );
        assert!((gutter_width(1, &mono(10.0)) - GUTTER_MIN_WIDTH).abs() < f32::EPSILON);
    }

    fn slice(
        text: &str,
        spans: &[Range<usize>],
        start: usize,
        len: usize,
    ) -> (String, Vec<Range<usize>>) {
        let shown = visible_range(text, start, len);
        let spans = spans
            .iter()
            .filter_map(|span| clip(text, &shown, span))
            .collect();
        (text[shown].to_owned(), spans)
    }

    /// A list of just `range`.
    fn one(range: Range<usize>) -> Vec<Range<usize>> {
        vec![range]
    }

    #[test]
    fn an_ascii_slice_from_mid_line() {
        assert_eq!(slice("abcdefghij", &[], 3, 4), ("defg".to_owned(), vec![]));
    }

    #[test]
    fn spans_cut_by_the_slice_are_clipped_and_rebased() {
        let (text, spans) = slice("abcdefghij", &[1..4, 6..9], 2, 6);
        assert_eq!(text, "cdefgh");
        assert_eq!(spans, [0..2, 4..6], "cd and gh");
        let (_, spans) = slice("abcdefghij", &one(0..10), 2, 6);
        assert_eq!(spans, one(0..6), "a span over the whole slice");
    }

    #[test]
    fn spans_outside_the_slice_are_dropped() {
        let (text, spans) = slice("abcdefghij", &[0..2, 8..10], 3, 4);
        assert_eq!(text, "defg");
        assert!(spans.is_empty(), "{spans:?}");
    }

    #[test]
    fn multi_byte_characters_are_never_split() {
        let text = "aé日本😀z";
        assert_eq!(slice(text, &[], 1, 3).0, "é日本");
        assert_eq!(slice(text, &[], 3, 2).0, "本😀");
        assert_eq!(slice(text, &[], 5, 9).0, "z");
        let whole = 0..text.len();
        let (shown, spans) = slice(text, &one(whole), 2, 3);
        assert_eq!(shown, "日本😀");
        assert_eq!(spans, one(0..shown.len()));
        let (shown, spans) = slice(text, &one(2..7), 1, 3);
        assert_eq!(shown, "é日本");
        assert_eq!(
            spans,
            one(0..8),
            "a span off char boundaries widens to them"
        );
    }

    #[test]
    fn an_offset_past_the_end_shows_nothing() {
        assert_eq!(slice("abc", &one(0..3), 10, 5), (String::new(), vec![]));
        assert_eq!(slice("abc", &one(0..3), 3, 5), (String::new(), vec![]));
    }

    fn model(old: &str, new: &str) -> DiffModel {
        DiffModel::build(old, new, crate::diff_model::DiffOptions::default())
    }

    /// [`ruler_marks`] over unwrapped rows.
    fn unwrapped_marks(model: &DiffModel, height: f32) -> Vec<RulerMark> {
        ruler_marks(model, &WrapLayout::identity(model.rows().len()), height)
    }

    /// Each marker's (top, height, kind), with the pixels rounded to tenths.
    fn marks(model: &DiffModel, height: f32) -> Vec<(f32, f32, HunkKind)> {
        unwrapped_marks(model, height)
            .into_iter()
            .map(|mark| {
                let tenths = |value: f32| (value * 10.0).round() / 10.0;
                (tenths(mark.top), tenths(mark.height), mark.kind)
            })
            .collect()
    }

    #[test]
    fn ruler_marks_sit_at_each_hunks_share_of_the_rows() {
        // Rows: a, b|B, c, d, e|-, f, g, -|h: eight rows, 10 px each.
        let diff = model("a\nb\nc\nd\ne\nf\ng\n", "a\nB\nc\nd\nf\ng\nh\n");
        assert_eq!(diff.rows().len(), 8, "{:?}", diff.rows());
        assert_eq!(
            marks(&diff, 80.0),
            [
                (10.0, 10.0, HunkKind::Mixed),
                (40.0, 10.0, HunkKind::Delete),
                (70.0, 10.0, HunkKind::Insert),
            ]
        );
    }

    #[test]
    fn a_hunk_of_several_rows_is_as_tall_as_its_share() {
        let diff = model("a\nb\nc\nd\n", "a\nb\nc\nd\nx\ny\nz\nw\n");
        assert_eq!(marks(&diff, 160.0), [(80.0, 80.0, HunkKind::Insert)]);
    }

    #[test]
    fn a_tiny_hunk_keeps_the_least_height_inside_the_ruler() {
        let lines: Vec<String> = (0..1000).map(|i| format!("line {i}")).collect();
        let old = lines.join("\n") + "\n";
        let new = format!("{old}added\n");
        let diff = model(&old, &new);
        let shown = marks(&diff, 100.0);
        assert_eq!(
            shown,
            [(98.0, 2.0, HunkKind::Insert)],
            "at the foot, not past it"
        );
        let first = format!(
            "changed\n{}",
            old.split_once('\n').map_or("", |(_, rest)| rest)
        );
        assert_eq!(
            marks(&model(&old, &first), 100.0),
            [(0.0, 2.0, HunkKind::Mixed)]
        );
    }

    #[test]
    fn no_marks_for_an_empty_diff_or_an_unlaid_ruler() {
        assert_eq!(
            unwrapped_marks(&model("", ""), 100.0),
            [] as [crate::diff_view::RulerMark; 0]
        );
        assert_eq!(
            unwrapped_marks(&model("a\n", "b\n"), 0.0),
            [] as [crate::diff_view::RulerMark; 0]
        );
        assert!(
            unwrapped_marks(&model("a\n", "a\n"), 100.0).is_empty(),
            "no hunks"
        );
    }

    #[test]
    fn a_zero_offset_leaves_a_short_line_as_it_is() {
        assert_eq!(
            slice("abc", &one(1..2), 0, 80),
            ("abc".to_owned(), one(1..2))
        );
    }
}
