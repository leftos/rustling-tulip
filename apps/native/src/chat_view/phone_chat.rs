//! The phone's chat: showing it, and selecting its text by a hold, the handles
//! and the edge scroll.

use std::ops::Range;

use gpui::{App, Bounds, Context, Pixels, Point, ScrollHandle, point, px};

use super::DragKind;
use super::handles::{
    EDGE_TICK, HandleDrag, HandleEnd, PHONE_MIN_RUN, PHONE_PANE, clamped, in_handle_area,
    phone_units, text_pos,
};
use super::rows::{edge_step, leave_bottom};
use crate::RootView;
use crate::chat::{self, ChatMode, DisplayRow, RowShape};
use crate::chat_select::{self, Selection, TextPos};
use crate::target::HostKey;

impl RootView {
    /// The phone now shows `shown`, a host's session, or no session: that
    /// session's chat loads while it can show, as a pane's would, and the
    /// last one shown unloads.
    pub(crate) fn show_phone_chat(&mut self, shown: Option<(HostKey, String)>, cx: &App) {
        // Another session, or none: the one shown before loses its selection.
        if let Some((_, before)) = self
            .chat
            .phone
            .as_ref()
            .filter(|before| shown.as_ref() != Some(*before))
            && let Some(chat) = self.chat.sessions.get_mut(before)
        {
            chat.drop_selection();
        }
        self.chat.phone = shown;
        self.chat.phone_refused = None;
        self.sync_chat_loads(cx);
    }

    /// The host's session the phone shows, while it shows one.
    pub(crate) fn phone_chat_shown(&self) -> Option<&(HostKey, String)> {
        self.chat.phone.as_ref()
    }

    /// The note the phone shows in place of its session's chat since the
    /// daemon refused to load it, while it does.
    #[must_use]
    pub fn phone_chat_note(&self) -> Option<&str> {
        self.chat.phone_refused.as_deref()
    }

    /// The rows the phone draws for session `session_id`'s chat, as plain
    /// data: Compact, folding only runs of four or more calls; none while it
    /// is not loaded.
    #[must_use]
    pub fn phone_chat_display_rows(&self, session_id: &str) -> Vec<RowShape> {
        self.chat
            .sessions
            .get(session_id)
            .map(|chat| {
                chat::display_rows_folding(chat.log.entries(), ChatMode::Compact, PHONE_MIN_RUN)
                    .iter()
                    .map(DisplayRow::shape)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Spec hook: the position in the phone chat's selectable text that
    /// window point `point` falls on, as plain data (entry id, unit index,
    /// byte): the text it is on, else the one nearest it above or below;
    /// none before the chat's texts have been painted.
    #[must_use]
    pub fn phone_chat_hit(&self, point: Point<Pixels>) -> Option<(String, u32, usize)> {
        self.chat
            .phone_text
            .borrow()
            .hit(point, self.phone_viewport())
    }

    /// The phone chat's scroll area, in window coordinates, once drawn.
    pub(super) fn phone_viewport(&self) -> Option<Bounds<Pixels>> {
        self.chat
            .scrolls
            .get(PHONE_PANE)
            .map(|scroll| scroll.handle().bounds())
    }

    /// The phone draws no chat now (another page, or no session): its last
    /// frame's texts are forgotten, so no hit reads them.
    pub(crate) fn forget_phone_chat_text(&self) {
        self.chat.phone_text.borrow_mut().forget();
    }

    /// A hold at window point `point` on the phone's chat of session
    /// `session_id`: on a selectable text the selection becomes the word
    /// under the finger, which a held drag widens from; anywhere else (a
    /// button, a muted row, white space, empty space, or before the chat
    /// has painted) nothing is selected and the selection stays. Whether
    /// the hold selected a word.
    pub(crate) fn phone_select_start(
        &mut self,
        session_id: &str,
        point: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let hit = self
            .chat
            .phone_text
            .borrow()
            .hit_inside(point, self.phone_viewport());
        let word = self.chat.sessions.get(session_id).and_then(|chat| {
            let (entry, unit, byte) = hit?;
            phone_units(chat, &self.chat.full_results, session_id).word_around(&TextPos {
                entry,
                unit,
                byte,
            })
        });
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return false;
        };
        chat.hold.clone_from(&word);
        let Some((start, end)) = word else {
            return false;
        };
        chat.selection = Some(Selection {
            anchor: start,
            focus: end,
        });
        cx.notify();
        true
    }

    /// The held finger of the hold that picked a word in session
    /// `session_id`'s phone chat is at window point `point`: the selection
    /// runs from that word to the text nearest the finger
    /// ([`chat_select::widen`]).
    pub(crate) fn phone_select_widen(
        &mut self,
        session_id: &str,
        point: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let held = self.chat.sessions.get(session_id);
        if held.is_some_and(|chat| chat.hold.is_some()) {
            self.track_drag_finger(session_id, point, DragKind::Hold, cx);
        }
        let hit = self
            .chat
            .phone_text
            .borrow()
            .hit(point, self.phone_viewport());
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return;
        };
        let (Some(word), Some((entry, unit, byte))) = (chat.hold.as_ref(), hit) else {
            return;
        };
        let focus = TextPos { entry, unit, byte };
        let units = phone_units(chat, &self.chat.full_results, session_id);
        let widened = chat_select::widen(&units, word, focus);
        if widened.is_some() && widened != chat.selection {
            chat.selection = widened;
            cx.notify();
        }
    }

    /// A finger took selection handle `end` of session `session_id`'s
    /// phone chat at window point `grab`: the selection's other end stays
    /// where it is, and the moving end aims at the finger plus the vector
    /// from `grab` to the handle's stem's middle, as the handle stands now.
    pub(crate) fn phone_handle_start(
        &mut self,
        session_id: &str,
        end: HandleEnd,
        grab: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let aim = self
            .chat
            .phone_text
            .borrow()
            .handles
            .and_then(|spots| Some(spots.of(end)?.aim_offset(grab - spots.origin)));
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return;
        };
        let units = phone_units(chat, &self.chat.full_results, session_id);
        let ordered = chat
            .selection
            .as_ref()
            .and_then(|selection| clamped(&units, selection))
            .and_then(|selection| selection.ordered(&units));
        chat.handle_drag = aim.zip(ordered).map(|(aim, (start, last))| HandleDrag {
            end,
            fixed: match end {
                HandleEnd::Start => last,
                HandleEnd::End => start,
            },
            aim,
        });
        cx.notify();
    }

    /// The finger dragging a selection handle of session `session_id`'s
    /// phone chat is at window point `finger`: the selection runs from the
    /// end that stays to the text nearest the point the handle aims at, so
    /// dragging past the other end swaps the ends; an empty selection is
    /// allowed while dragging.
    pub(crate) fn phone_handle_move(
        &mut self,
        session_id: &str,
        finger: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let dragging = self.chat.sessions.get(session_id);
        if dragging.is_some_and(|chat| chat.handle_drag.is_some()) {
            self.track_drag_finger(session_id, finger, DragKind::Handle, cx);
        }
        let viewport = self.phone_viewport();
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return;
        };
        let Some(drag) = chat.handle_drag.as_ref() else {
            return;
        };
        let aimed = finger + drag.aim;
        let Some(hit) = self.chat.phone_text.borrow().hit(aimed, viewport) else {
            return;
        };
        let moved = Some(Selection {
            anchor: drag.fixed.clone(),
            focus: text_pos(hit),
        });
        if moved != chat.selection {
            chat.selection = moved;
            cx.notify();
        }
    }

    /// The finger dragging a selection handle of session `session_id`'s
    /// phone chat lifted or was cancelled: the drag ends, and the selection
    /// stays as it last moved.
    pub(crate) fn phone_handle_end(&mut self, session_id: &str, cx: &mut Context<Self>) {
        self.end_drag_finger(session_id);
        if let Some(chat) = self.chat.sessions.get_mut(session_id) {
            chat.handle_drag = None;
            cx.notify();
        }
    }

    /// The held finger of a hold on session `session_id`'s phone chat
    /// lifted or was cancelled: its drag ends, and the selection stays as
    /// it last widened.
    pub(crate) fn phone_select_hold_end(&mut self, session_id: &str) {
        self.end_drag_finger(session_id);
    }

    /// The finger of a selection drag the phone claimed on session
    /// `session_id`'s chat, dragging `kind`, is at window point `finger`:
    /// the edge scroll reads it, and its tick starts unless one runs.
    fn track_drag_finger(
        &mut self,
        session_id: &str,
        finger: Point<Pixels>,
        kind: DragKind,
        cx: &mut Context<Self>,
    ) {
        self.chat.drag_finger = Some((session_id.to_owned(), finger, kind));
        self.start_edge_tick(cx);
    }

    /// The selection drag on session `session_id`'s phone chat is over:
    /// the edge scroll has no finger to follow.
    fn end_drag_finger(&mut self, session_id: &str) {
        if self
            .chat
            .drag_finger
            .as_ref()
            .is_some_and(|(id, _, _)| id == session_id)
        {
            self.chat.drag_finger = None;
        }
    }

    /// Starts the edge scroll's tick unless one runs or no drag is under
    /// way: every [`EDGE_TICK`] it scrolls the phone chat by [`edge_step`]
    /// over the time since the last tick ([`Self::edge_tick`]), until that
    /// stops it or the view is gone.
    fn start_edge_tick(&mut self, cx: &mut Context<Self>) {
        if self.chat.edge_ticking || self.chat.drag_finger.is_none() {
            return;
        }
        self.chat.edge_ticking = true;
        cx.spawn(async move |this, cx| {
            let mut last = cx.background_executor().now();
            loop {
                cx.background_executor().timer(EDGE_TICK).await;
                let now = cx.background_executor().now();
                let dt = now.saturating_duration_since(last).as_secs_f32();
                last = now;
                match this.update(cx, |root, cx| root.edge_tick(dt, cx)) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(err) => {
                        tracing::debug!("the edge scroll's root view has gone: {err:#}");
                        break;
                    }
                }
            }
        })
        .detach();
    }

    /// One tick of the edge scroll, `dt` seconds after the last: whether
    /// it goes on ([`Self::edge_scroll`]); when it does not, the tick ends.
    fn edge_tick(&mut self, dt: f32, cx: &mut Context<Self>) -> bool {
        let going = self.edge_scroll(dt, cx);
        if !going {
            self.chat.edge_ticking = false;
        }
        going
    }

    /// While a selection drag's finger is in the phone chat's edge band,
    /// with its session the one the phone shows: scrolls the chat by
    /// [`edge_step`] over `dt` seconds ([`leave_bottom`]), within its rows,
    /// and moves the drag again at the finger, so the selection follows the
    /// rows under it; a chat already at its end there neither scrolls nor
    /// redraws, and waits. Whether the tick goes on: no drag, another
    /// session, no chat drawn or a finger outside the bands stop it, and so
    /// does a selection gone or no longer in the chat's texts, which also
    /// ends the drag's finger.
    fn edge_scroll(&mut self, dt: f32, cx: &mut Context<Self>) -> bool {
        let Some((session_id, finger, kind)) = self.chat.drag_finger.clone() else {
            return false;
        };
        let Some((view, handle)) = self.phone_scroll_of(&session_id) else {
            return false;
        };
        if !self.phone_selection_resolves(&session_id) {
            self.chat.drag_finger = None;
            return false;
        }
        let unit = px(1.0);
        let step = edge_step(finger.y / unit, view.top() / unit, view.bottom() / unit, dt);
        if step == 0.0 {
            return false;
        }
        let offset = handle.offset();
        let max = (handle.max_offset().y / unit).max(0.0);
        let from = -offset.y / unit;
        let to = (from + leave_bottom(step, from, max)).clamp(0.0, max);
        if (to - from).abs() > f32::EPSILON {
            handle.set_offset(point(offset.x, px(-to)));
            match kind {
                DragKind::Handle => self.phone_handle_move(&session_id, finger, cx),
                DragKind::Hold => self.phone_select_widen(&session_id, finger, cx),
            }
            cx.notify();
        }
        true
    }

    /// The phone chat's scroll area, in window coordinates, and its scroll
    /// handle, while the phone shows session `session_id`'s chat.
    fn phone_scroll_of(&self, session_id: &str) -> Option<(Bounds<Pixels>, ScrollHandle)> {
        let shown = self
            .chat
            .phone
            .as_ref()
            .is_some_and(|(_, id)| id == session_id);
        let scroll = self.chat.scrolls.get(PHONE_PANE).filter(|_| shown)?;
        let handle = scroll.handle().clone();
        Some((handle.bounds(), handle))
    }

    /// Whether session `session_id`'s chat has a selection that still lies
    /// in its texts.
    fn phone_selection_resolves(&self, session_id: &str) -> bool {
        self.chat.sessions.get(session_id).is_some_and(|chat| {
            let units = phone_units(chat, &self.chat.full_results, session_id);
            chat.selection
                .as_ref()
                .and_then(|selection| clamped(&units, selection))
                .and_then(|selection| selection.ordered(&units))
                .and_then(|ordered| units.resolve(&ordered))
                .is_some()
        })
    }

    /// Spec hook: how many times the phone's chat body has been built.
    #[must_use]
    pub fn phone_chat_renders(&self) -> usize {
        self.chat.phone_chat_renders.get()
    }

    /// Spec hook: the window points the phone chat's start and end
    /// selection handles aim at (each stem's middle), as the latest frame
    /// measured them; `None` unless both handles are drawn.
    #[must_use]
    pub fn phone_chat_handle_aims(&self) -> Option<(Point<Pixels>, Point<Pixels>)> {
        let spots = self.chat.phone_text.borrow().handles?;
        let (start, end) = spots.start.zip(spots.end)?;
        Some((
            spots.origin + start.stem_middle(),
            spots.origin + end.stem_middle(),
        ))
    }

    /// Spec hook: selects session `session_id`'s chat text from `anchor` to
    /// `focus`, each as plain data (entry id, unit index, byte); the
    /// phone's chat draws it while that chat stays loaded.
    pub fn set_phone_chat_selection(
        &mut self,
        session_id: &str,
        anchor: (String, u32, usize),
        focus: (String, u32, usize),
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = self.chat.sessions.get_mut(session_id) {
            chat.selection = Some(Selection {
                anchor: text_pos(anchor),
                focus: text_pos(focus),
            });
            cx.notify();
        }
    }

    /// Ends session `session_id`'s phone chat selection, with the hold it
    /// grew from and any handle drag; specs call it too.
    pub fn clear_phone_chat_selection(&mut self, session_id: &str, cx: &mut Context<Self>) {
        self.end_drag_finger(session_id);
        if let Some(chat) = self.chat.sessions.get_mut(session_id) {
            chat.drop_selection();
            cx.notify();
        }
    }

    /// The Copy button's tap on session `session_id`'s phone chat: the
    /// selection goes on the clipboard, with the copied chip, and ends. An
    /// empty selection copies nothing, so the clipboard keeps what it held;
    /// specs call it too.
    pub fn phone_copy_selection(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let text = self.phone_chat_selected_text(session_id);
        if !text.is_empty() {
            self.copy_to_clipboard(&text, cx);
        }
        self.clear_phone_chat_selection(session_id, cx);
    }

    /// Whether a release at window point `at` lies inside a selection
    /// handle's hit area, as the latest frame measured them: such a tap
    /// keeps the selection.
    pub(crate) fn phone_chat_release_on_handle(&self, at: Point<Pixels>) -> bool {
        in_handle_area(self.chat.phone_text.borrow().handles, at)
    }

    /// Spec hook: each (entry id, unit index, bytes) the phone chat's
    /// latest frame drew on the selection's colour, in drawing order.
    #[must_use]
    pub fn phone_chat_painted_selection(&self) -> Vec<(String, u32, Range<usize>)> {
        self.chat.phone_text.borrow().painted_ranges.clone()
    }

    /// Spec hook: the byte range the composer of session `session_id`
    /// selects, its caret when empty; none without a composer.
    #[must_use]
    pub fn chat_composer_selection(&self, session_id: &str, cx: &App) -> Option<Range<usize>> {
        let chat = self.chat.sessions.get(session_id)?;
        let composer = chat.composer.as_ref()?;
        Some(composer.input.read(cx).selected_range())
    }

    /// Spec hook: the text session `session_id`'s chat selection copies, as
    /// the phone draws the chat; empty without a selection.
    #[must_use]
    pub fn phone_chat_selected_text(&self, session_id: &str) -> String {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return String::new();
        };
        let units = phone_units(chat, &self.chat.full_results, session_id);
        chat.selection
            .as_ref()
            .and_then(|selection| clamped(&units, selection))
            .map(|selection| chat_select::selected_text(&units, &selection))
            .unwrap_or_default()
    }
}
