//! The phone's text selection handles and Copy button: where they go, how
//! they are drawn and dragged, and the text units a selection covers.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Hsla, Pixels, Point, ScrollHandle, Size, Window, canvas,
    div, point, prelude::*, px,
};
use protocol::ChatEntry;

use super::SessionChat;
use super::tool_rows::drawn_tool_result;
use crate::UI_TEXT_SIZE;
use crate::chat::{self, ChatMode};
use crate::chat_full_result::FullResults;
use crate::chat_select::{Selection, TextPos, Units};
use crate::driver_id::DriverId as _;
use crate::fonts;
use crate::text_select::{TextRegistry, align_shift};
use crate::ui_theme::UiTheme;

/// How often the edge scroll's tick runs.
pub(super) const EDGE_TICK: Duration = Duration::from_millis(16);

impl TextRegistry {
    /// Where the handle of the selection's end `pos` goes, relative to
    /// `origin`: the caret before byte `pos.byte` of its drawn text, snapped
    /// to whole pixels, and its line's height; `None` when that text was not
    /// drawn or the caret lies outside `viewport` (the chat's scroll area).
    fn spot(
        &self,
        pos: &TextPos,
        origin: Point<Pixels>,
        viewport: Option<Bounds<Pixels>>,
    ) -> Option<HandleSpot> {
        let text = self
            .texts
            .iter()
            .find(|text| text.entry == pos.entry && text.unit == pos.unit)?;
        let layout = &text.layout;
        let at = layout.position_for_index(pos.byte)?;
        // The middle of the caret's row picks the row whose offset it takes.
        let row_y = at.y + layout.line_height() / 2.0;
        let caret = point(at.x + align_shift(layout, text.align, row_y), at.y);
        if !viewport.is_none_or(|view| view.contains(&caret)) {
            return None;
        }
        Some(HandleSpot {
            caret: point((caret.x - origin.x).round(), (caret.y - origin.y).round()),
            line_height: layout.line_height(),
        })
    }
}

/// The side of a hit area that takes a finger: the phone's touch target
/// (`TOUCH_TARGET` in `phone/home_view.rs`).
const HANDLE_TARGET: f32 = 44.0;
/// A selection handle's stem width.
const HANDLE_STEM: f32 = 2.0;
/// A selection handle's knob diameter.
const HANDLE_KNOB: f32 = 10.0;

/// Which end of the phone chat's selection a handle moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandleEnd {
    /// The selection's first end, in reading order; its knob sits above.
    Start,
    /// The selection's last end, in reading order; its knob sits below.
    End,
}

impl HandleEnd {
    /// The handle's driver id, also the key of its touch-drag state.
    pub(crate) fn key(self) -> &'static str {
        match self {
            HandleEnd::Start => "phone-chat-handle-start",
            HandleEnd::End => "phone-chat-handle-end",
        }
    }
}

/// Where one selection handle draws: its end's caret point (the top of the
/// caret's line, where the stem's left edge starts) and that line's height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct HandleSpot {
    pub(super) caret: Point<Pixels>,
    pub(super) line_height: Pixels,
}

impl HandleSpot {
    /// The middle of the stem, where the handle aims.
    pub(super) fn stem_middle(self) -> Point<Pixels> {
        point(
            self.caret.x + px(HANDLE_STEM / 2.0),
            self.caret.y + self.line_height / 2.0,
        )
    }

    /// The knob's centre: centred on the stem, half a knob above its top
    /// for the start, half a knob below its bottom for the end.
    pub(super) fn knob_centre(self, end: HandleEnd) -> Point<Pixels> {
        let x = self.caret.x + px(HANDLE_STEM / 2.0);
        match end {
            HandleEnd::Start => point(x, self.caret.y - px(HANDLE_KNOB / 2.0)),
            HandleEnd::End => point(x, self.caret.y + self.line_height + px(HANDLE_KNOB / 2.0)),
        }
    }

    /// The vector from `grab`, where a finger took the handle (in the
    /// spot's own coordinates), to the stem's middle, which a drag adds to
    /// the finger to find the text it aims at: the end moves from where it
    /// is, wherever on the hit area the finger took it.
    pub(super) fn aim_offset(self, grab: Point<Pixels>) -> Point<Pixels> {
        self.stem_middle() - grab
    }

    /// The top-left of the handle's square hit area, centred on its knob.
    pub(super) fn hit_origin(self, end: HandleEnd) -> Point<Pixels> {
        let knob = self.knob_centre(end);
        let half = px(HANDLE_TARGET / 2.0);
        point(knob.x - half, knob.y - half)
    }
}

/// The selection handles a frame measured: each end's spot, relative to
/// `origin` (the window point of the rows' box the handles draw in), and
/// that box's size; an end is `None` when its caret was not drawn inside
/// the chat's scroll area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct HandleSpots {
    pub(super) origin: Point<Pixels>,
    pub(super) layer: Size<Pixels>,
    pub(super) start: Option<HandleSpot>,
    pub(super) end: Option<HandleSpot>,
}

impl HandleSpots {
    /// End `end`'s spot.
    pub(super) fn of(self, end: HandleEnd) -> Option<HandleSpot> {
        match end {
            HandleEnd::Start => self.start,
            HandleEnd::End => self.end,
        }
    }

    /// Whether window point `at` lies inside a drawn handle's square hit
    /// area, within the layer that clips it.
    fn covers(self, at: Point<Pixels>) -> bool {
        if !Bounds::new(self.origin, self.layer).contains(&at) {
            return false;
        }
        let side = px(HANDLE_TARGET);
        [HandleEnd::Start, HandleEnd::End].into_iter().any(|end| {
            self.of(end).is_some_and(|spot| {
                let origin = self.origin + spot.hit_origin(end);
                Bounds::new(origin, gpui::size(side, side)).contains(&at)
            })
        })
    }
}

/// Whether window point `at` lies inside a hit area of the handles
/// `spots` measured; never with no handles.
pub(super) fn in_handle_area(spots: Option<HandleSpots>, at: Point<Pixels>) -> bool {
    spots.is_some_and(|spots| spots.covers(at))
}

/// The Copy button's label.
const COPY_LABEL: &str = "Copy";
/// The Copy button's horizontal padding.
const COPY_PAD: f32 = 14.0;
/// The Copy button's corner radius.
const COPY_RADIUS: f32 = 8.0;

/// The Copy button's size, a touch target tall and its label plus its
/// padding and border wide, and its label's text size.
#[expect(
    clippy::cast_precision_loss,
    reason = "the label is four characters, far inside f32's exact integer range"
)]
pub(super) fn copy_button_size(cx: &App) -> (Size<Pixels>, Pixels) {
    let text_size = fonts::ui_px(cx, UI_TEXT_SIZE);
    let text = cx.text_system();
    let id = text.resolve_font(&gpui::font(fonts::ui_family(cx)));
    let measured: anyhow::Result<f32> = COPY_LABEL
        .chars()
        .map(|ch| {
            text.advance(id, text_size, ch)
                .map(|advance| advance.width / px(1.0))
        })
        .sum();
    // A face without one of the label's glyphs: a full em a letter.
    let label = measured.unwrap_or(COPY_LABEL.chars().count() as f32 * (text_size / px(1.0)));
    let width = label.ceil() + 2.0 * COPY_PAD + 2.0;
    (gpui::size(px(width), px(HANDLE_TARGET)), text_size)
}

/// The phone chat's Copy button at `origin` in the handle layer, of
/// `size`, its label at `text_size`; a tap on it runs `on_copy` and goes
/// no further.
pub(super) fn copy_button(
    origin: Point<Pixels>,
    (size, text_size): (Size<Pixels>, Pixels),
    t: &UiTheme,
    on_copy: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id("phone-chat-copy")
        .driver_id(|| "phone-chat-copy".to_owned())
        .absolute()
        .left(origin.x)
        .top(origin.y)
        .w(size.width)
        .h(size.height)
        .flex()
        .items_center()
        .justify_center()
        .px(px(COPY_PAD))
        .rounded(px(COPY_RADIUS))
        .bg(gpui::rgb(t.popover))
        .border_1()
        .border_color(gpui::rgb(t.popover_edge))
        .text_color(gpui::rgb(t.text))
        .text_size(text_size)
        .on_click(move |_: &ClickEvent, window, cx| {
            cx.stop_propagation();
            on_copy(window, cx);
        })
        .child(COPY_LABEL)
        .into_any_element()
}

/// The (start, end) spots of `spots` the Copy button is placed from: each
/// end whose caret lies inside `view` (the chat's scroll area), the one in
/// view standing in for the other when only one is; none when neither is.
/// A dragged handle's spot outside the view keeps its drag area but never
/// places the button.
pub(super) fn copy_spots(
    spots: HandleSpots,
    view: Option<Bounds<Pixels>>,
) -> Option<(HandleSpot, HandleSpot)> {
    let shown = |spot: Option<HandleSpot>| {
        spot.filter(|spot| view.is_none_or(|view| view.contains(&(spots.origin + spot.caret))))
    };
    let (start, end) = (shown(spots.start), shown(spots.end));
    Some((start.or(end)?, end.or(start)?))
}

/// The gap between the Copy button and the handle hit area it sits beside.
const COPY_GAP: f32 = 4.0;

/// The top-left of the phone chat's Copy button, of size `button`, in a
/// handle layer of size `layer`, for a selection whose ends draw at
/// `start` and `end`: its bottom edge [`COPY_GAP`] above the top of the
/// start handle's hit area, centred on the start's caret and kept inside
/// the layer's width; when that would put its top above the layer's top,
/// its top edge [`COPY_GAP`] below the bottom of the end handle's hit
/// area instead, still centred on the start's caret; when it fits there
/// neither, its bottom on the layer's bottom, its top never above the
/// layer's top.
pub(super) fn copy_button_origin(
    start: HandleSpot,
    end: HandleSpot,
    layer: Size<Pixels>,
    button: Size<Pixels>,
) -> Point<Pixels> {
    let unit = px(1.0);
    let (width, height) = (button.width / unit, button.height / unit);
    let right = (layer.width / unit - width).max(0.0);
    let x = (start.caret.x / unit - width / 2.0).clamp(0.0, right);
    let above = start.hit_origin(HandleEnd::Start).y / unit - COPY_GAP - height;
    let below = end.hit_origin(HandleEnd::End).y / unit + HANDLE_TARGET + COPY_GAP;
    let lowest = (layer.height / unit - height).max(0.0);
    let y = if above >= 0.0 {
        above
    } else {
        below.min(lowest)
    };
    point(px(x), px(y))
}

/// A selection handle's drag in progress: the handle the finger took, the
/// selection's end that stays, and the vector added to the finger to find
/// the end that moves.
pub(super) struct HandleDrag {
    pub(super) end: HandleEnd,
    pub(super) fixed: TextPos,
    pub(super) aim: Point<Pixels>,
}

/// The touch-drag areas of the two selection handles, which the phone's
/// session view makes (each over its handle's hit area).
pub(crate) struct HandleAreas {
    /// The start handle's area.
    pub(crate) start: AnyElement,
    /// The end handle's area.
    pub(crate) end: AnyElement,
}

/// A selection handle drawn at `spot` in `color`: a 44 px square hit area
/// centred on its knob, tagged with its driver id and holding `area`, with
/// the stem and the knob drawn inside it; they take no input.
pub(super) fn handle_element(
    end: HandleEnd,
    spot: HandleSpot,
    color: Hsla,
    area: AnyElement,
) -> AnyElement {
    let origin = spot.hit_origin(end);
    let knob = spot.knob_centre(end) - origin;
    div()
        .driver_id(|| end.key().to_owned())
        .absolute()
        .left(origin.x)
        .top(origin.y)
        .size(px(HANDLE_TARGET))
        .child(
            div()
                .absolute()
                .left(spot.caret.x - origin.x)
                .top(spot.caret.y - origin.y)
                .w(px(HANDLE_STEM))
                .h(spot.line_height)
                .bg(color),
        )
        .child(
            div()
                .absolute()
                .left(knob.x - px(HANDLE_KNOB / 2.0))
                .top(knob.y - px(HANDLE_KNOB / 2.0))
                .size(px(HANDLE_KNOB))
                .rounded_full()
                .bg(color),
        )
        .child(area)
        .into_any_element()
}

/// The (start, end) spots of `spots` and the layer's size, as a frame
/// draws its handles and its Copy button from.
type SpotPair = (Option<HandleSpot>, Option<HandleSpot>, Size<Pixels>);

/// The [`SpotPair`] of `spots`.
fn spot_pair(spots: Option<HandleSpots>) -> Option<SpotPair> {
    spots.map(|spots| (spots.start, spots.end, spots.layer))
}

/// A canvas over the rows' box that measures, once the rows before it are
/// laid out, where the handles of the selection's ordered `ends` go, and
/// stores that in `registry`; when it differs from `drawn`, the spots this
/// frame drew its handles at, the window draws again, so frames settle.
/// The handle a finger drags (`dragged`) is measured wherever its caret
/// is, inside the chat's scroll area or not, so it keeps its drag area.
pub(super) fn handle_measure(
    registry: Rc<RefCell<TextRegistry>>,
    ends: Option<(TextPos, TextPos)>,
    viewport: Option<ScrollHandle>,
    drawn: Option<HandleSpots>,
    dragged: Option<HandleEnd>,
) -> impl IntoElement {
    canvas(
        move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let view = viewport.as_ref().map(ScrollHandle::bounds);
            let view_of = |end: HandleEnd| view.filter(|_| dragged != Some(end));
            let measured = ends.as_ref().map(|(start, end)| {
                let registry = registry.borrow();
                HandleSpots {
                    origin: bounds.origin,
                    layer: bounds.size,
                    start: registry.spot(start, bounds.origin, view_of(HandleEnd::Start)),
                    end: registry.spot(end, bounds.origin, view_of(HandleEnd::End)),
                }
            });
            registry.borrow_mut().handles = measured;
            if spot_pair(measured) != spot_pair(drawn) {
                // A refresh while drawing is ignored: ask once this frame is done.
                window.defer(cx, |window, _| window.refresh());
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The phone chat's selectable texts, in the order it draws them: Compact,
/// folding only runs of four or more calls.
pub(super) fn phone_units(chat: &SessionChat, results: &FullResults, session_id: &str) -> Units {
    let rows = chat::display_rows_folding(chat.log.entries(), ChatMode::Compact, PHONE_MIN_RUN);
    let result_of = |tool_id: &str| {
        let Some(ChatEntry::Tool {
            result: Some(outcome),
            ..
        }) = chat.log.get(tool_id)
        else {
            return None;
        };
        Some(drawn_tool_result(results.get(session_id, tool_id), outcome).to_owned())
    };
    Units::build(
        &rows,
        |id| chat.docs.get(id).map(|answer| answer.doc.as_ref()),
        |id| chat.log.is_expanded(id),
        |id| chat.log.is_run_open(id),
        result_of,
    )
}

/// `selection` with both ends moved into `units` ([`Units::clamp`]); `None`
/// when either end's entry has no units any more.
pub(super) fn clamped(units: &Units, selection: &Selection) -> Option<Selection> {
    Some(Selection {
        anchor: units.clamp(&selection.anchor)?,
        focus: units.clamp(&selection.focus)?,
    })
}

/// A position from a spec hook's plain data: (entry id, unit index, byte).
pub(super) fn text_pos((entry, unit, byte): (String, u32, usize)) -> TextPos {
    TextPos { entry, unit, byte }
}

/// The pane id the phone's shown session's chat loads and scrolls under.
pub(crate) const PHONE_PANE: &str = "phone";
/// The fewest read, search and run calls in a row the phone folds into one
/// row.
pub(super) const PHONE_MIN_RUN: usize = 4;
