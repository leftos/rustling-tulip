//! Draws the phone's Terminal page: the shown session's live terminal
//! filling the page, its Quick replies while they are open, and the key
//! bar under them. The terminal opens while the page shows and closes once
//! it leaves, through one sync each frame. The page only renders and
//! forwards taps; the bar's logic is [`super::key_bar`]'s.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, ClickEvent, ClipboardItem, Context, DispatchPhase, Div, Edges, Entity, HitboxBehavior,
    Pixels, ScrollEvent, ScrollHandle, Stateful, Window, canvas, div, prelude::*, px,
};

use super::home_view::{SIDE_PADDING, TOUCH_TARGET};
use super::hosts_view::phone_button;
use super::key_bar::KeyBar;
use super::key_grid::{self, GridKey, KeyAction};
use super::pasteboard::PasteSpot;
use super::session::Page;
use super::session_view::{KeySurface, QuickTarget, paste_label, record_paste_bounds, status_line};
use super::settings_view::BACK_LABEL;
use super::terminal_fit::{self, Pan};
use super::{PhoneLayout, PhoneRoot};
use crate::RootView;
use crate::buttons::{ButtonKind, ButtonLook, ButtonSize, Layer, button, button_look};
use crate::driver_id::DriverId as _;
use crate::target::HostKey;
use crate::term_view::{TerminalPane, TypedFilter};
use crate::ui_theme::theme;

/// The room between the bar's keys, and around the bar.
const BAR_GAP: f32 = 4.0;

/// The horizontal padding of each of the bar's keys.
const BAR_KEY_PAD: f32 = 6.0;

/// The widest a bar key draws, so a long label truncates rather than runs on.
const BAR_KEY_MAX: f32 = 96.0;

/// The landscape bar's status box: its least width, side padding and text
/// size, the keys' own size so the word reads beside them.
const BAR_STATUS_MIN: f32 = 56.0;
const BAR_STATUS_PAD: f32 = 8.0;
const BAR_STATUS_TEXT_SIZE: f32 = 13.0;

/// A pinned key set off from the bar's scroll row: the bar's gap, a 1 px
/// divider in the bar's line colour, then this much more room before the
/// key, so the scroll's cut edge reads as a scroll edge.
fn set_off(key: Stateful<Div>, line: u32) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .pl(px(BAR_GAP))
        .border_l_1()
        .border_color(gpui::rgb(line))
        .child(key.flex_none().min_w(px(TOUCH_TARGET)))
}

/// The width the Terminal bar's scroll row takes at rest: `None` while
/// every key fits in `slot` or no key does, else the largest key right edge
/// in `rights` at most `slot`.
fn whole_keys_width(slot: f32, rights: &[f32]) -> Option<f32> {
    let last = *rights.last()?;
    if last <= slot {
        return None;
    }
    rights
        .iter()
        .copied()
        .filter(|&right| right <= slot)
        .reduce(f32::max)
}

/// Whether the Terminal bar's row rests at its start. A fling past the start
/// leaves a positive offset until the row is next laid out, which rests there
/// too.
fn bar_at_rest(scroll: &ScrollHandle) -> bool {
    scroll.offset().x >= px(0.0)
}

/// A check filling the slot of the Terminal bar's scroll row, so its bounds
/// are the slot's: once layout has placed the keys, it works out the width
/// that ends the row on a key boundary while it rests at its start and, when
/// that is not the stored `bar_width`, stores it and asks for another frame.
fn whole_keys_check(heights: Rc<TerminalHeights>) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            if !bar_at_rest(&heights.bar_scroll) {
                return;
            }
            let rights: Vec<f32> = (0..)
                .map_while(|ix| heights.bar_scroll.bounds_for_item(ix))
                .map(|item| f32::from(item.right() - bounds.left()))
                .collect();
            let computed = whole_keys_width(f32::from(bounds.size.width), &rights).map(px);
            if heights.bar_width.get() != computed {
                heights.bar_width.set(computed);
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

/// Where a row of bar keys draws, which decides what its keys do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BarKeys {
    /// The Terminal page's bar: a tap presses the key, Ctrl lights while it
    /// is armed, and the system paste control sits over Paste.
    Terminal,
    /// The Keys page's read-only preview of the bar: the same keys, which
    /// take no tap, Ctrl unlit, and no paste control.
    Preview,
}

impl BarKeys {
    /// The driver id of the row's sideways scroll.
    fn scroll_id(self) -> &'static str {
        match self {
            Self::Terminal => "phone-key-bar-scroll",
            Self::Preview => "phone-keys-preview",
        }
    }

    /// The driver id of `key`'s button in the row.
    fn key_id(self, key: &GridKey) -> String {
        match self {
            Self::Terminal => format!("phone-bar-{}", key.id),
            Self::Preview => format!("phone-keys-preview-{}", key.id),
        }
    }
}

/// A preview key's button: the bar key's look with no hover or press fill
/// and the default cursor, since it takes no tap.
fn preview_button(selector: &str, kind: ButtonKind, cx: &Context<PhoneRoot>) -> Stateful<Div> {
    let look = button_look(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        kind,
        ButtonSize::Large,
        false,
        Layer::Base,
        &theme(cx),
    );
    button(
        selector,
        ButtonLook {
            opacity: 1.0,
            ..look
        },
    )
}

/// `base` sized as a bar key: at least a touch target, at most
/// [`BAR_KEY_MAX`] wide, its label truncated.
fn bar_key_sized(base: Stateful<Div>) -> Stateful<Div> {
    base.flex_none()
        .min_w(px(TOUCH_TARGET))
        .max_w(px(BAR_KEY_MAX))
        .min_h(px(TOUCH_TARGET))
        .px(px(BAR_KEY_PAD))
        .truncate()
}

/// One preview key tagged `selector` holding `label`, as the bar draws a
/// key, which takes no tap: the key editor's preview of the key it builds.
pub(super) fn preview_key(selector: &str, label: String, cx: &Context<PhoneRoot>) -> Stateful<Div> {
    bar_key_sized(preview_button(selector, ButtonKind::Outlined, cx)).child(label)
}

/// The Hide key's label, pinned at the bar's right end.
const HIDE_LABEL: &str = "Hide";

/// The Keyboard key's label, pinned where Hide sits while a tap cannot raise
/// the keyboard.
const KEYBOARD_LABEL: &str = "Keyboard";

/// What a tap on the phone's terminal does while the keyboard is down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalTap {
    /// The tap raises the keyboard.
    RaisesKeyboard,
    /// The program reports the mouse, so the tap is its click and the key
    /// bar's Keyboard key raises the keyboard.
    Clicks,
}

impl TerminalTap {
    /// What a tap on `pane` does now.
    fn of(pane: &TerminalPane) -> Self {
        if pane.reports_mouse() {
            Self::Clicks
        } else {
            Self::RaisesKeyboard
        }
    }
}

/// The points one line of a line-counted scroll pans the terminal by.
const PAN_LINE: f32 = 20.0;

/// The Terminal page's measured heights, in points, shared with the
/// canvases that measure them as a frame draws: the terminal's rest height
/// and what took room from its clip box.
#[derive(Debug, Default)]
pub(super) struct TerminalHeights {
    /// The terminal's rest height, once a frame worked it out.
    rest: Cell<Option<f32>>,
    /// The clip box's height on the last frame.
    clip: Cell<f32>,
    /// The page's height on the last frame: the clip box, the Quick dock and
    /// the key bar's row.
    page: Cell<f32>,
    /// The key bar's row height when it last drew.
    key_bar: Cell<f32>,
    /// The Quick dock's height when it last drew.
    dock: Cell<f32>,
    /// The Show prompt row's height when it last drew.
    prompt: Cell<f32>,
    /// The height the raised keyboard covers, from the insets.
    cover: Cell<f32>,
    /// The safe area's top, right, bottom and left insets on the last
    /// frame.
    safe: Cell<Option<[f32; 4]>>,
    /// The Terminal page's key bar scroll, read to decide whether its row
    /// is at its start.
    bar_scroll: ScrollHandle,
    /// The key bar row's width at rest: the right edge of its last whole
    /// key while the rest need scrolling.
    bar_width: Cell<Option<Pixels>>,
}

/// What a frame of the Terminal page drew, for its clip box's measure.
#[derive(Clone, Copy, Debug)]
struct TerminalFrame {
    /// Whether the on-screen keyboard was up.
    keyboard_up: bool,
    /// Whether the Quick dock was open.
    quick: bool,
    /// Whether the Show prompt row drew under the page.
    prompt: bool,
    /// The height the raised keyboard covered.
    cover: f32,
}

impl TerminalFrame {
    /// Whether nothing took room from the clip box: the keyboard down, the
    /// Quick dock closed and no Show prompt.
    fn at_rest(self) -> bool {
        !self.keyboard_up && self.cover <= 0.0 && !self.quick && !self.prompt
    }
}

/// Which row under or beside the clip box a measure records.
#[derive(Clone, Copy, Debug)]
pub(super) enum HeightSlot {
    /// The Terminal page: its clip box, the Quick dock and the key bar's
    /// row.
    Page,
    /// The key bar's row.
    KeyBar,
    /// The Quick dock.
    Dock,
    /// The Show prompt row.
    Prompt,
}

impl TerminalHeights {
    /// Forgets the rest height, so the next frame works it out again.
    pub(super) fn clear(&self) {
        self.rest.set(None);
    }

    /// Records the safe area's insets: a change, as a rotation brings,
    /// forgets the rest height, so the next frame works it out again.
    pub(super) fn note_safe_area(&self, safe: Edges<Pixels>) {
        let safe = [safe.top, safe.right, safe.bottom, safe.left].map(f32::from);
        let changed = |was: [f32; 4]| {
            was.iter()
                .zip(&safe)
                .any(|(was, now)| (was - now).abs() > f32::EPSILON)
        };
        if self.safe.replace(Some(safe)).is_some_and(changed) {
            self.clear();
        }
    }

    /// The terminal's rest height, once a frame worked it out.
    pub(super) fn rest(&self) -> Option<f32> {
        self.rest.get()
    }

    /// Records the height the raised keyboard covers, and returns how much
    /// of the terminal this frame's box hides: nothing at rest, else the
    /// keyboard's cover plus the open Quick dock's height, capped at the
    /// rest height. The frame decides it, never the last frame's box, so a
    /// keyboard that just dropped hides nothing.
    fn hidden(&self, cover: f32, frame: TerminalFrame) -> f32 {
        self.cover.set(cover);
        let dock = if frame.quick { self.dock.get() } else { 0.0 };
        let covered = frame.cover + dock;
        self.rest.get().map_or(covered, |rest| covered.min(rest))
    }

    /// Records one frame's clip box height. A frame at rest takes it as the
    /// rest height. Any other frame seeds the rest height afresh from the
    /// height the page leaves the box, which goes below zero when the key
    /// bar and the dock overflow it rather than being floored away, back
    /// plus what took room from it, so a text-size change reaches the rest
    /// height without waiting for a frame at rest.
    ///
    /// Returns:
    ///     Whether the rest height or the clip box's height changed, so the
    ///     page must draw again.
    fn record(&self, clip: f32, frame: TerminalFrame) -> bool {
        let clip = clip.max(0.0);
        let rest = if frame.at_rest() {
            clip
        } else {
            let dock = if frame.quick { self.dock.get() } else { 0.0 };
            let prompt = if frame.prompt { self.prompt.get() } else { 0.0 };
            let box_height = self.page.get() - self.key_bar.get() - dock;
            terminal_fit::seed_rest(box_height, frame.cover, dock, prompt)
        };
        let moved = |from: f32, to: f32| (from - to).abs() > f32::EPSILON;
        let changed =
            self.rest.get().is_none_or(|was| moved(was, rest)) || moved(self.clip.get(), clip);
        self.rest.set(Some(rest));
        self.clip.set(clip);
        changed
    }

    /// A layer over the clip box that, once every row of the frame has
    /// been measured, records the box's height and asks for another frame
    /// when the terminal's heights changed.
    fn clip_measure(this: &Rc<Self>, frame: TerminalFrame) -> impl IntoElement {
        let heights = Rc::clone(this);
        canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                if heights.record(f32::from(bounds.size.height), frame) {
                    // A refresh while drawing is ignored: ask once this frame is done.
                    window.defer(cx, |window, _| window.refresh());
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// A layer over the row `slot` names that records its height.
    pub(super) fn measure(this: &Rc<Self>, slot: HeightSlot) -> impl IntoElement {
        let heights = Rc::clone(this);
        canvas(
            move |bounds, _, _| {
                let height = f32::from(bounds.size.height);
                match slot {
                    HeightSlot::Page => heights.page.set(height),
                    HeightSlot::KeyBar => heights.key_bar.set(height),
                    HeightSlot::Dock => heights.dock.set(height),
                    HeightSlot::Prompt => heights.prompt.set(height),
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

impl PhoneRoot {
    /// Opens the shown session's terminal while its Terminal page shows and
    /// closes it otherwise; a terminal newly opened gets a fresh key bar,
    /// the keyboard's focus and the bar's sticky Ctrl for typed text. While
    /// it is open, the terminal records whether the keyboard is up, which
    /// decides whether a tap puts it away, and keeps the height its clip
    /// box hides for the page to draw it at its rest height: nothing at
    /// rest, else the keyboard's cover plus the open Quick dock's height,
    /// capped at the rest height. Neither the keyboard, the Quick dock nor
    /// Show prompt re-sizes the terminal: every frame off rest seeds the
    /// rest height afresh from the page's own measures, so a text-size
    /// change reaches it. The rest height is measured again when the page
    /// opens. The pan over the hidden rows starts over when the page opens
    /// or closes and while nothing is hidden.
    pub(super) fn sync_terminal(
        &mut self,
        keyboard_up: bool,
        cover: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((host, session_id)) = self.wanted_terminal(cx) else {
            self.terminal_hidden = 0.0;
            self.terminal_heights.clear();
            self.terminal_pan = Pan::default();
            self.terminal_watch = None;
            self.terminal_viewport = None;
            // Only the terminal this sync opened is closed here.
            if self.terminal_open.take().is_some() {
                self.root.update(cx, RootView::close_phone_terminal);
            }
            return;
        };
        self.root.update(cx, |root, cx| {
            root.open_phone_terminal(&host, &session_id, window, cx);
        });
        if let Some(pane) = self.terminal_pane(cx) {
            pane.update(cx, |pane, _| pane.set_phone_keyboard_up(keyboard_up));
        }
        let wanted = (host, session_id);
        if self.terminal_open.as_ref() != Some(&wanted) {
            tracing::debug!(
                session_id = wanted.1.as_str(),
                "phone: the terminal page opened"
            );
            self.terminal_open = Some(wanted);
            self.terminal_pan = Pan::default();
            self.terminal_heights.clear();
            // The open claims its first size; only a later change re-claims.
            self.terminal_viewport = None;
            *self.key_bar.borrow_mut() = KeyBar::new();
            self.terminal_quick = false;
            if let Some(pane) = self.terminal_pane(cx) {
                // A page over the session's keeps its own focused field.
                if !self.page_covered() {
                    pane.read(cx).focus_handle().focus(window, cx);
                }
                let filter = self.typed_ctrl(cx);
                pane.update(cx, |pane, _| pane.set_typed_filter(Some(filter)));
                self.terminal_tap = TerminalTap::of(pane.read(cx));
                self.terminal_watch =
                    Some(cx.observe(&pane, |this, _, cx| this.follow_terminal(cx)));
            }
        }
        self.claim_on_resize(window, cx);
        let frame = self.current_frame(keyboard_up, cover, cx);
        let hidden = self.terminal_heights.hidden(cover, frame);
        self.terminal_hidden = hidden;
        // Nothing hidden clamps the pan to none.
        self.terminal_pan = self.terminal_pan.clamped(hidden);
        self.terminal_need = self.cursor_need(cx);
    }

    /// A rotation resized the window's viewport under the open terminal:
    /// [`Self::reclaim_terminal_size`], as its open did. A keyboard leaves
    /// the viewport as it is, so it never claims; the list pane's toggle
    /// reclaims on its own.
    fn claim_on_resize(&mut self, window: &Window, cx: &mut Context<Self>) {
        let viewport = window.viewport_size();
        let previous = self.terminal_viewport.replace(viewport);
        if previous.is_some_and(|previous| previous != viewport) {
            self.reclaim_terminal_size(cx);
        }
    }

    /// The open terminal's rest height is measured again and its pane is
    /// marked resized, so the size it measures next claims the PTY: after a
    /// viewport change, or a list pane hidden or shown beside it.
    pub(super) fn reclaim_terminal_size(&mut self, cx: &mut Context<Self>) {
        self.terminal_heights.clear();
        if let Some(pane) = self.terminal_pane(cx) {
            pane.update(cx, |pane, _| pane.mark_resized());
        }
    }

    /// After the terminal redraws: the page redraws too when its program
    /// turned mouse reports on or off, which decides the key bar's Keyboard
    /// key, or when the cursor's row moved what the pan must show, so the
    /// row stays in sight.
    fn follow_terminal(&mut self, cx: &mut Context<Self>) {
        let tap = self
            .terminal_pane(cx)
            .map_or(TerminalTap::RaisesKeyboard, |pane| {
                TerminalTap::of(pane.read(cx))
            });
        if tap != self.terminal_tap {
            self.terminal_tap = tap;
            cx.notify();
        }
        if self.terminal_hidden <= 0.0 {
            return;
        }
        let need = self.cursor_need(cx);
        if (need - self.terminal_need).abs() > f32::EPSILON {
            self.terminal_need = need;
            cx.notify();
        }
    }

    /// The session whose terminal shows now: the shown one, while its shown
    /// page is the Terminal page.
    fn wanted_terminal(&self, cx: &App) -> Option<(HostKey, String)> {
        let header = self.session_header(cx)?;
        if self.shown_page(header.chat_mirrored) != Page::Terminal {
            return None;
        }
        self.shown.clone()
    }

    /// The phone's open terminal, if any.
    pub(super) fn terminal_pane(&self, cx: &App) -> Option<Entity<TerminalPane>> {
        self.root.read(cx).phone_terminal_view()
    }

    /// The filter that turns a character typed on the soft keyboard into
    /// its Ctrl keystroke while the bar's Ctrl is armed, and redraws the bar
    /// when it does.
    fn typed_ctrl(&self, cx: &mut Context<Self>) -> TypedFilter {
        let key_bar = Rc::clone(&self.key_bar);
        let phone = cx.weak_entity();
        Box::new(move |text, cx| {
            let keystroke = key_bar.borrow_mut().typed(text)?;
            if phone.update(cx, |_, cx| cx.notify()).is_err() {
                tracing::debug!("phone: a typed Ctrl after the phone's root was dropped");
            }
            Some(keystroke)
        })
    }

    /// The frame this render draws, from what takes room from the clip box.
    fn current_frame(&self, keyboard_up: bool, cover: f32, cx: &App) -> TerminalFrame {
        TerminalFrame {
            keyboard_up,
            quick: self.terminal_quick,
            prompt: self.show_prompt_drawn(cx),
            cover,
        }
    }

    /// The Terminal page's body: the terminal filling it, the Quick replies
    /// while they are open, and the key bar. The terminal sits in a clip
    /// box at its rest height, anchored by its bottom, so a raised
    /// keyboard, the Quick dock or Show prompt hides its top rows rather
    /// than shrinking it, and the pan picks the rows shown. Until a frame
    /// measured the rest height the box draws empty, so the terminal's
    /// first size is its rest height's.
    pub(super) fn terminal_page(
        &self,
        session_id: &str,
        keyboard_up: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let hidden = self.terminal_hidden;
        let (_, bottom) = self
            .terminal_pan
            .effective(hidden, self.cursor_need(cx))
            .edges(hidden);
        let pane = self.terminal_heights.rest().map(|rest| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .h(px(rest))
                .bottom(px(bottom))
                .flex()
                .flex_col()
                .children(self.terminal_pane(cx))
        });
        let frame = self.current_frame(keyboard_up, self.terminal_heights.cover.get(), cx);
        let screen = div()
            .driver_id(|| "phone-session-terminal".to_owned())
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .children(pane)
            .child(Self::terminal_pan_layer(cx))
            .child(TerminalHeights::clip_measure(&self.terminal_heights, frame));
        let t = theme(cx);
        let quick = self.terminal_quick.then(|| {
            let dock = div()
                .px(px(SIDE_PADDING))
                .py(px(BAR_GAP))
                .border_t_1()
                .border_color(gpui::rgb(t.line))
                .child(self.quick_dock(session_id, QuickTarget::Terminal, &t, cx));
            // A borderless box, so the measure takes the dock's border in.
            div()
                .relative()
                .flex_none()
                .child(dock)
                .child(TerminalHeights::measure(
                    &self.terminal_heights,
                    HeightSlot::Dock,
                ))
        });
        // The bar's own box is borderless, so the measure takes its rows in.
        let bar = div()
            .relative()
            .flex_none()
            .child(self.key_bar_row(keyboard_up, cx))
            .child(TerminalHeights::measure(
                &self.terminal_heights,
                HeightSlot::KeyBar,
            ));
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(screen)
            .children(quick)
            .child(bar)
            .child(TerminalHeights::measure(
                &self.terminal_heights,
                HeightSlot::Page,
            ))
    }

    /// An empty layer over the terminal's clip box that, before the
    /// terminal sees a vertical drag over the box, pans the terminal while
    /// the drag can move the pan; at either bound the drag goes on to the
    /// terminal's own scroll. It acts only where a hit test reaches it, so
    /// a layer over it (the prompt sheet, its scrim) takes its own drags. A
    /// pan sends nothing to the session.
    fn terminal_pan_layer(cx: &Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                        return;
                    }
                    let delta_y =
                        f32::from(event.delta.pixel_delta(px(PAN_LINE), hitbox.bounds.size).y);
                    let consumed = this
                        .update(cx, |this, cx| {
                            let need = this.cursor_need(cx);
                            let (pan, consumed) =
                                this.terminal_pan
                                    .drag_shown(delta_y, this.terminal_hidden, need);
                            this.terminal_pan = pan;
                            if consumed {
                                cx.notify();
                            }
                            // A pan's still start and lift move nothing, and
                            // reaching the terminal they would count as input
                            // and claim its size.
                            let still = delta_y.abs() <= f32::EPSILON;
                            consumed || (still && this.terminal_hidden > 0.0)
                        })
                        .unwrap_or(false);
                    if consumed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The least pan that keeps the open terminal's cursor row on the
    /// bottom row its clip box shows, the rows above it showing; none
    /// without a laid-out terminal or a measured rest height.
    fn cursor_need(&self, cx: &App) -> f32 {
        if self.terminal_hidden <= 0.0 {
            return 0.0;
        }
        let Some(rest) = self.terminal_heights.rest() else {
            return 0.0;
        };
        let row_bottom = self
            .terminal_pane(cx)
            .and_then(|pane| pane.read(cx).cursor_row_bottom());
        row_bottom.map_or(0.0, |bottom| {
            terminal_fit::cursor_need(self.terminal_hidden, rest, bottom)
        })
    }

    /// The key bar: one sideways-scrolling row of the grid's keys in order,
    /// Ctrl lit while it is armed, then Hide pinned at its end while the
    /// on-screen keyboard is up, or Keyboard while it is down and the
    /// program reports the mouse, so a tap is its click and cannot raise
    /// it; Back and the status pinned at its start while the terminal fills
    /// the screen.
    fn key_bar_row(&self, keyboard_up: bool, cx: &mut Context<Self>) -> Div {
        let row = self.bar_keys_row(BarKeys::Terminal, cx);
        let check = whole_keys_check(Rc::clone(&self.terminal_heights));
        let scroll = div().relative().flex_1().min_w_0().child(row).child(check);
        let line = theme(cx).line;
        let hide = keyboard_up.then(|| {
            let key = phone_button("phone-bar-hide", ButtonKind::Outlined, cx)
                .min_h(px(TOUCH_TARGET))
                .px(px(BAR_KEY_PAD))
                .child(HIDE_LABEL)
                .on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                    crate::keyboard::lower(window);
                    cx.notify();
                }));
            set_off(key, line)
        });
        let raise = (!keyboard_up && self.terminal_tap == TerminalTap::Clicks).then(|| {
            let key = phone_button("phone-bar-keyboard", ButtonKind::Outlined, cx)
                .min_h(px(TOUCH_TARGET))
                .px(px(BAR_KEY_PAD))
                .child(KEYBOARD_LABEL)
                .on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                    crate::keyboard::raise(window);
                    cx.notify();
                }));
            set_off(key, line)
        });
        div()
            .driver_id(|| "phone-key-bar".to_owned())
            .flex_none()
            .flex()
            .gap(px(BAR_GAP))
            .px(px(SIDE_PADDING))
            .py(px(BAR_GAP))
            .children(self.bar_lead(cx))
            .child(scroll)
            .children(hide)
            .children(raise)
    }

    /// The saved keys in their order as one sideways-scrolling row of bar
    /// keys, drawn for `keys`: the Terminal bar's, or the Keys page's preview
    /// of it. It reads the saved keys each time it draws.
    pub(super) fn bar_keys_row(&self, keys: BarKeys, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut scroll = div()
            .id(keys.scroll_id())
            .driver_id(|| keys.scroll_id().to_owned())
            .flex()
            .gap(px(BAR_GAP))
            .overflow_x_scroll();
        if keys == BarKeys::Preview {
            // On the Settings page a sideways swipe on the preview must not
            // scroll the page, nor an upward one the preview.
            scroll = scroll.restrict_scroll_to_axis();
        } else {
            let heights = &self.terminal_heights;
            scroll = scroll
                .track_scroll(&heights.bar_scroll)
                .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()));
            if bar_at_rest(&heights.bar_scroll)
                && let Some(width) = heights.bar_width.get()
            {
                scroll = scroll.max_w(width);
            }
        }
        let saved = self.root.read(cx).sidebar.ui_state().phone_keys.clone();
        for (index, key) in key_grid::resolved(saved.as_deref()).iter().enumerate() {
            scroll = scroll.child(self.bar_key(index, key, keys, cx));
        }
        scroll
    }

    /// One bar key: its label, truncated, Ctrl lit while `armed`, dimmed
    /// while the key does nothing. On the Terminal bar a tap presses it and
    /// the system paste control sits over Paste, as over the composer's
    /// Paste button; the preview's keys take no tap and record no paste
    /// spot.
    fn bar_key(
        &self,
        index: usize,
        key: &GridKey,
        keys: BarKeys,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let armed = keys == BarKeys::Terminal && self.key_bar.borrow().armed();
        let kind = if key.action == KeyAction::Ctrl && armed {
            ButtonKind::Primary
        } else {
            ButtonKind::Outlined
        };
        let dimmed = key_grid::is_inert(key);
        let base = match keys {
            BarKeys::Terminal => phone_button(&keys.key_id(key), kind, cx),
            BarKeys::Preview => preview_button(&keys.key_id(key), kind, cx),
        };
        let drawn = bar_key_sized(base);
        let drawn = if keys == BarKeys::Preview {
            drawn.child(key.label.clone())
        } else if key.action == KeyAction::Paste {
            drawn.child(paste_label(
                &keys.key_id(key),
                key.label.clone().into(),
                false,
            ))
        } else {
            drawn.child(key.label.clone())
        };
        let drawn = drawn.when(dimmed, |button| {
            button.opacity(crate::spawn_view::DISABLED_OPACITY)
        });
        if keys == BarKeys::Preview {
            return drawn;
        }
        let drawn = drawn.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.press_grid_key(index, KeySurface::Terminal, window, cx);
        }));
        if key.action == KeyAction::Paste {
            record_paste_bounds(drawn, PasteSpot::Terminal)
        } else {
            drawn
        }
    }

    /// While the terminal fills the screen, pinned at the bar's start
    /// outside its sideways scroll: Back, a back step that returns to the
    /// two panes on the session's Chat page, and the session's status, as
    /// the header it replaces draws them.
    fn bar_lead(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.layout != PhoneLayout::TerminalFull {
            return None;
        }
        let header = self.session_header(cx)?;
        let t = theme(cx);
        let back = phone_button("phone-bar-back", ButtonKind::Outlined, cx)
            .flex_none()
            .min_h(px(TOUCH_TARGET))
            .px(px(BAR_KEY_PAD))
            .child(BACK_LABEL)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.session_back(cx)));
        // The header's status word in a box of its own, at the keys' size,
        // a divider between it and the keys.
        let status = header.status.map(|(word, tone)| {
            status_line(word, tone, &t, cx)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(BAR_STATUS_MIN))
                .min_h(px(TOUCH_TARGET))
                .px(px(BAR_STATUS_PAD))
                .text_size(crate::fonts::ui_px(cx, BAR_STATUS_TEXT_SIZE))
                .whitespace_nowrap()
                .border_r_1()
                .border_color(gpui::rgb(t.line))
        });
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(BAR_GAP))
                .child(back)
                .children(status),
        )
    }

    /// The session the open terminal shows, as this page opened it.
    pub(super) fn terminal_session(&self) -> Option<String> {
        self.terminal_open.as_ref().map(|(_, id)| id.clone())
    }

    /// Paste's tap: the clipboard's text pasted into `pane`, bracketed when
    /// the program asked; a clipboard with no text sends nothing.
    pub(super) fn paste_into_terminal(
        pane: Option<Entity<TerminalPane>>,
        session_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let (Some(pane), Some(session_id)) = (pane, session_id) else {
            return;
        };
        let text = crate::clipboard::read(cx)
            .as_ref()
            .and_then(ClipboardItem::text)
            .filter(|text| !text.is_empty());
        let Some(text) = text else {
            tracing::debug!("phone: Paste with no text on the clipboard");
            return;
        };
        pane.update(cx, |pane, cx| pane.paste_text(&text, &session_id, cx));
    }

    /// A Quick reply's tap on the Terminal page: `bytes` typed through the
    /// terminal, and the replies close.
    pub(super) fn quick_into_terminal(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if let Some(pane) = self.terminal_pane(cx) {
            pane.update(cx, |pane, cx| pane.type_bytes(bytes, cx));
        }
        self.terminal_quick = false;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of the page that drew what the arguments name.
    fn frame(keyboard_up: bool, quick: bool, prompt: bool, cover: f32) -> TerminalFrame {
        TerminalFrame {
            keyboard_up,
            quick,
            prompt,
            cover,
        }
    }

    /// Heights whose terminal was measured at rest with `rest` points of
    /// clip box, the page 56 points taller for its key bar.
    fn resting_at(rest: f32) -> TerminalHeights {
        let heights = TerminalHeights::default();
        heights.page.set(rest + 56.0);
        heights.key_bar.set(56.0);
        heights.record(rest, frame(false, false, false, 0.0));
        assert_eq!(heights.rest(), Some(rest));
        heights
    }

    /// An 800-point page with a 56-point key bar: the terminal at rest is
    /// 744 points tall.
    const REST: f32 = 744.0;

    #[test]
    fn a_frame_at_rest_records_the_clip_box_as_the_rest_height() {
        let heights = TerminalHeights::default();
        heights.page.set(800.0);
        heights.key_bar.set(56.0);
        heights.record(744.0, frame(false, false, false, 0.0));
        assert_eq!(heights.rest(), Some(REST));
    }

    #[test]
    fn a_frame_whose_rows_fit_the_page_seeds_the_rest_height() {
        // The keyboard's 336 points and the Show prompt row's 44 leave 420
        // of the page, 244 of them the clip box once the 120-point dock and
        // the 56-point key bar took theirs.
        let heights = TerminalHeights::default();
        heights.page.set(420.0);
        heights.key_bar.set(56.0);
        heights.dock.set(120.0);
        heights.prompt.set(44.0);
        heights.record(244.0, frame(true, true, true, 336.0));
        assert_eq!(heights.rest(), Some(REST));
    }

    #[test]
    fn a_frame_whose_rows_overflow_the_page_seeds_the_rest_height() {
        let at_rest = resting_at(REST);

        // The dock, the key bar and the prompt overflow the 420-point page
        // by 36 points, so the clip box measures none of itself at all.
        let overflow = TerminalHeights::default();
        overflow.page.set(420.0);
        overflow.key_bar.set(56.0);
        overflow.dock.set(400.0);
        overflow.prompt.set(44.0);
        overflow.record(0.0, frame(true, true, true, 336.0));

        assert_eq!(overflow.rest(), at_rest.rest());
        assert_eq!(
            overflow.rest(),
            Some(REST),
            "not the page plus the overflow"
        );
    }

    #[test]
    fn a_frame_off_rest_moves_the_rest_height_to_its_seed() {
        // A text-size change shrinks the key bar from 56 to 40 points while
        // the keyboard stays up, and the page grows by what the bar lost.
        let heights = TerminalHeights::default();
        heights.page.set(420.0);
        heights.key_bar.set(56.0);
        heights.record(364.0, frame(true, false, false, 336.0));
        assert_eq!(heights.rest(), Some(700.0));

        heights.page.set(436.0);
        heights.key_bar.set(40.0);
        heights.record(396.0, frame(true, false, false, 336.0));
        assert_eq!(heights.rest(), Some(732.0), "the new metrics' seed");
    }

    #[test]
    fn a_frame_at_rest_hides_nothing() {
        let heights = resting_at(600.0);
        let hidden = heights.hidden(0.0, frame(false, false, false, 0.0));
        assert!(hidden.abs() < f32::EPSILON, "{hidden}");
    }

    #[test]
    fn a_raised_keyboard_hides_its_cover() {
        let heights = resting_at(600.0);
        let hidden = heights.hidden(302.0, frame(true, false, false, 302.0));
        assert!((hidden - 302.0).abs() < f32::EPSILON, "{hidden}");
    }

    #[test]
    fn a_raised_keyboard_over_the_dock_hides_both() {
        let heights = resting_at(600.0);
        heights.dock.set(120.0);
        let hidden = heights.hidden(302.0, frame(true, true, false, 302.0));
        assert!((hidden - 422.0).abs() < f32::EPSILON, "{hidden}");
    }

    #[test]
    fn a_dropped_keyboard_over_the_dock_hides_the_dock_alone() {
        // The keyboard up over the open dock: 100 of the page's points go
        // to the dock, so the rest height seeds 600 from a 354-point page.
        let heights = TerminalHeights::default();
        heights.dock.set(100.0);
        heights.page.set(354.0);
        heights.key_bar.set(56.0);
        heights.record(198.0, frame(true, true, false, 302.0));
        assert_eq!(heights.rest(), Some(600.0));
        let up = heights.hidden(302.0, frame(true, true, false, 302.0));
        assert!((up - 402.0).abs() < f32::EPSILON, "{up}");

        // It drops with the dock still open: the dock alone hides rows now.
        let down = heights.hidden(0.0, frame(false, true, false, 0.0));
        assert!(
            (down - 100.0).abs() < f32::EPSILON,
            "not the last frame's cover: {down}"
        );
    }

    #[test]
    fn a_keyboard_down_frame_hides_nothing_after_a_raised_keyboard_frame() {
        // A 656-point page under a 302-point keyboard: the box is 298 tall,
        // and the rest height the frame seeds is 600.
        let heights = TerminalHeights::default();
        heights.page.set(354.0);
        heights.key_bar.set(56.0);
        heights.record(298.0, frame(true, false, false, 302.0));
        assert_eq!(heights.rest(), Some(600.0));
        let up = heights.hidden(302.0, frame(true, false, false, 302.0));
        assert!((up - 302.0).abs() < f32::EPSILON, "{up}");

        let down = heights.hidden(0.0, frame(false, false, false, 0.0));
        assert!(
            down.abs() < f32::EPSILON,
            "not the last frame's box: {down}"
        );
    }

    #[test]
    fn the_hidden_height_never_passes_the_rest_height() {
        let heights = resting_at(200.0);
        heights.dock.set(120.0);
        let hidden = heights.hidden(302.0, frame(true, true, false, 302.0));
        assert!((hidden - 200.0).abs() < f32::EPSILON, "{hidden}");
    }

    #[test]
    fn whole_keys_width_is_none_when_every_key_fits() {
        assert_eq!(whole_keys_width(400.0, &[60.0, 120.0, 180.0]), None);
    }

    #[test]
    fn whole_keys_width_ends_at_the_last_whole_key() {
        assert_eq!(whole_keys_width(150.0, &[60.0, 120.0, 180.0]), Some(120.0));
    }

    #[test]
    fn whole_keys_width_is_none_when_no_key_fits() {
        assert_eq!(whole_keys_width(50.0, &[60.0, 120.0]), None);
    }

    #[test]
    fn whole_keys_width_keeps_the_whole_width_on_an_exact_fit() {
        assert_eq!(whole_keys_width(180.0, &[60.0, 120.0, 180.0]), None);
    }

    #[test]
    fn whole_keys_width_is_none_without_keys() {
        assert_eq!(whole_keys_width(400.0, &[]), None);
    }
}
