//! The docked issue detail: the pane right of the board with its drag
//! divider, or over the whole of a narrow tab, and its header, actions and
//! sections. What it shows is [`crate::plan_detail`]'s; this module renders it
//! and holds the clicks, the drag and the key that change it.

use std::mem;

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Div, FontWeight, IntoElement, Keystroke, MouseButton,
    MouseDownEvent, Pixels, ScrollHandle, SharedString, Stateful, StyledText, Window, canvas, div,
    point, prelude::*, px,
};
use protocol::{ClientMessage, PlanColumn, PlanIssue, PlanIssueDetail, PlanIssueRef};

use super::card::priority_mark_view;
use super::{BOARD_MIN_WIDTH, Scene, repo_dot, state_button, text};
use crate::appearance::parse_color;
use crate::dashboard_view::state_colour;
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::fonts::{DEFAULT_FAMILY, ui_px, ui_text_size, ui_weight};
use crate::linear_card_view::issue_dot;
use crate::plan::PlanFilter;
use crate::plan_detail::{HeldComment, HeldDetail, Prose, Waits, fills_tab, pane_width};
use crate::repo_remove::is_live;
use crate::scrollbar::Scrollbar;
use crate::sidebar::can_attach;
use crate::status_glyph::{GlyphSize, glyph_view};
use crate::target::HostKey;
use crate::ui_theme::UiTheme;
use crate::viewer_md_view::{LinkRoute, Painter, render_row};
use crate::{Drag, RootView, drag_handle, tooltip};

/// What the pane says while it holds nothing but what the board knows.
const LOADING: &str = "Loading the issue…";
/// The pane's small text: its header lines, rows and ages.
pub(super) const SMALL_TEXT: f32 = 12.0;
/// The title's text size.
const TITLE_TEXT: f32 = 15.5;
/// A sub-issue's state mark, in px.
const MARK: f32 = 8.0;

/// Where the Plan tab's body was last laid out, in px.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlanRoom {
    width: f32,
    right: f32,
}

impl RootView {
    /// Whether the pane holds the selected issue's detail.
    #[must_use]
    pub fn plan_detail_known(&self) -> bool {
        self.plan_ui.detail.held().is_some()
    }

    /// The issue the pane shows for `identifier`: the board's copy, else the
    /// detail held, else any team's backlog.
    pub(super) fn known_plan_issue(&self, identifier: &str) -> Option<&PlanIssue> {
        let held = self.plan_ui.detail.held();
        let store = &self.plan_ui.store;
        store
            .board_issue(identifier)
            .or(held.map(|held| &held.issue))
            .or_else(|| store.issue(identifier))
    }

    /// A click on `identifier`'s card: selects it, or closes the pane when it
    /// was selected.
    pub fn toggle_plan_detail(
        &mut self,
        identifier: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plan_ui.detail.selected() == Some(identifier) {
            self.close_plan_detail(window, cx);
        } else {
            self.select_plan_issue(identifier, window, cx);
        }
    }

    /// Shows issue `identifier` in the pane from its top, asking This PC for
    /// its detail; no change when it is the one shown.
    pub(crate) fn select_plan_issue(
        &mut self,
        identifier: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plan_ui.detail.select(identifier) {
            self.plan_ui.detail_scroll = Scrollbar::default();
            self.plan_ui.reveal_start = false;
            self.sync_plan_detail();
            // The click takes the keyboard from the sidebar, so Esc is the
            // pane's.
            self.focus_active_pane(window, cx);
            cx.notify();
        }
    }

    /// Closes the pane and gives the keyboard back to the active tab.
    fn close_plan_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.plan_ui.detail.close() {
            self.focus_active_pane(window, cx);
            cx.notify();
        }
    }

    /// An Esc nothing above the pane took: closes the form open on its issue,
    /// else the pane. Returns whether the pane was open over the main window's
    /// Plan tab.
    pub(crate) fn on_plan_detail_escape(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let free = crate::unmodified(ks) && self.drag.is_none() && self.is_main_window(window);
        if !free || !self.plan_active() {
            return false;
        }
        let Some(identifier) = self.plan_ui.detail.selected().map(str::to_owned) else {
            return false;
        };
        if !self.close_plan_start(&identifier, window, cx) {
            self.close_plan_detail(window, cx);
        }
        true
    }

    /// While the tab shows over a board, asks This PC for the selected
    /// issue's detail when none was asked for or the board has a later
    /// change of it.
    pub(crate) fn sync_plan_detail(&mut self) {
        if !self.plan_board_known() {
            return;
        }
        let read = self.plan_ui.store.was_read();
        self.plan_ui.detail.note_board(read);
        if !self.plan_active() || !self.plan_supported() {
            return;
        }
        let Some(identifier) = self.plan_ui.detail.selected() else {
            return;
        };
        let updated_at = self
            .plan_ui
            .store
            .issue(identifier)
            .and_then(|issue| issue.updated_at);
        let Some(identifier) = self.plan_ui.detail.due(updated_at).map(str::to_owned) else {
            return;
        };
        let id = self.plan_ui.detail.ask(updated_at);
        self.send_to(
            &HostKey::Local,
            ClientMessage::GetPlanIssue {
                identifier,
                request_id: Some(id),
            },
        );
    }

    /// Ends detail request `id`, refused with `message`; returns whether it
    /// was one of the pane's.
    pub(crate) fn plan_detail_refused(&mut self, id: &str, message: &str) -> bool {
        let refused = self.plan_ui.detail.refused(id, message);
        if refused {
            // The board may have been read while the request was out.
            self.sync_plan_detail();
        }
        refused
    }

    /// Holds `detail`, the answer to request `id`; one not in flight is
    /// ignored.
    pub(crate) fn on_plan_detail(&mut self, id: &str, detail: &PlanIssueDetail) {
        if !self.plan_ui.detail.answered(id) {
            tracing::debug!(id, "a Plan detail answer nothing waits for");
            return;
        }
        let issues = self.issue_context_of(&HostKey::Local);
        let held = HeldDetail::new(detail.clone(), &issues);
        self.plan_ui.detail.hold(held);
        // The board may have moved on while the request was out.
        self.sync_plan_detail();
    }

    /// Follows a drag of the pane's divider to `x`; the release saves it.
    pub(crate) fn drag_plan_detail(&mut self, x: f32) {
        if let Some(room) = self.plan_ui.room {
            let filter = PlanFilter {
                detail_width: Some(pane_width(Some(room.right - x), room.width)),
                ..self.sidebar.plan_filter().clone()
            };
            self.sidebar.set_plan_filter(filter);
        }
    }

    /// The tab's body: `board`, the pane docked right of it while an issue is
    /// selected, or the pane alone where the two do not fit.
    pub(super) fn plan_body(
        &self,
        board: Div,
        scene: &Scene<'_>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(identifier) = self
            .plan_ui
            .detail
            .selected()
            .filter(|_| self.plan_served())
        else {
            return vec![board.into_any_element()];
        };
        let tab = self.plan_ui.room.map_or(f32::INFINITY, |room| room.width);
        let t = &scene.t;
        let fills = fills_tab(tab, BOARD_MIN_WIDTH);
        let content = self.detail_content(identifier, fills, scene, cx);
        let pane = div()
            .flex()
            .h_full()
            .bg(gpui::rgb(t.surface))
            .driver_id(|| "plan-detail".to_owned());
        if fills {
            return vec![
                pane.flex_1()
                    .min_w(px(0.0))
                    .child(content)
                    .into_any_element(),
            ];
        }
        let active = matches!(self.drag, Some(Drag::PlanDetail));
        let divider = drag_handle("plan-detail-divider", true, active, t)
            .driver_id(|| "plan-detail-divider".to_owned())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.drag = Some(Drag::PlanDetail);
                    cx.stop_propagation();
                }),
            );
        let width = pane_width(self.sidebar.plan_filter().detail_width, tab);
        let pane = pane.flex_none().w(px(width)).child(divider).child(content);
        vec![board.into_any_element(), pane.into_any_element()]
    }

    /// Everything in the pane for `identifier`, in one scroll; with `back`, a
    /// way back to the board first.
    fn detail_content(
        &self,
        identifier: &str,
        back: bool,
        scene: &Scene<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &scene.t;
        let ui = &self.plan_ui.detail;
        let held = ui.held();
        let known = self.known_plan_issue(identifier);
        let back = back.then(|| {
            state_button("plan-detail-back", t, cx)
                .child("‹ Board")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_plan_detail(window, cx);
                }))
        });
        // A form outlives what is known of its issue, as over a lost connection.
        let form = match known {
            Some(_) => None,
            None => self.start_form(identifier, t, cx),
        };
        let loading = held.is_none() && ui.error().is_none();
        let title = held.map(|held| &held.issue).or(known);
        div()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .child(
                div()
                    .id("plan-detail-body")
                    .driver_id(|| "plan-detail-body".to_owned())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(self.plan_ui.detail_scroll.handle())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(10.0))
                            .px(px(16.0))
                            .py(px(12.0))
                            .children(back)
                            .child(header_line(identifier, known, t, cx))
                            .children(title.map(|issue| title_view(issue, cx)))
                            .children(self.meta_slot(held, loading && known.is_some(), scene, cx))
                            .children(known.map(|issue| self.actions(identifier, issue, t, cx)))
                            .children(form)
                            .children(ui.error().map(|words| error_line(words, t)))
                            .when(loading, |body| body.child(loading_line(t)))
                            .children(
                                held.map(|held| self.sections(held, scene, cx))
                                    .unwrap_or_default(),
                            ),
                    ),
            )
            .child(self.plan_ui.detail_scroll.overlay())
    }

    /// The meta line's slot: the line once `held` is, and with `reserve` (while
    /// a known issue loads) a line's room for it, so the actions below it stay
    /// put when it arrives.
    fn meta_slot(
        &self,
        held: Option<&HeldDetail>,
        reserve: bool,
        scene: &Scene<'_>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if let Some(held) = held {
            return Some(self.meta_line(held, scene, cx));
        }
        reserve.then(|| {
            div()
                .text_size(ui_px(cx, SMALL_TEXT))
                .driver_id(|| "plan-detail-meta-reserve".to_owned())
                .child("\u{a0}")
        })
    }

    /// `held`'s repo, project, releases, labels, assignee and parent, each
    /// when it is set. The project is named as the board lists it, else as the
    /// detail does, else left out; "No project" is for an issue with none.
    fn meta_line(&self, held: &HeldDetail, scene: &Scene<'_>, cx: &mut Context<Self>) -> Div {
        let t = scene.t;
        let issue = &held.issue;
        let repo = scene.team_repo(&issue.team_key).map(|look| {
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(repo_dot(look.accent, &t))
                .child(look.name.clone())
        });
        let project = match issue.project_id.as_deref() {
            Some(id) => self
                .plan_ui
                .store
                .project_name(id)
                .or(held.project_name.as_deref())
                .map(str::to_owned),
            None => Some("No project".to_owned()),
        };
        let project = project.map(|name| {
            let selector = format!("plan-detail-project={name}");
            div().driver_id(move || selector).child(name)
        });
        let labels = issue.labels.iter().map(|label| {
            div()
                .px(px(6.0))
                .rounded(px(4.0))
                .bg(gpui::rgb(t.chip))
                .child(label.clone())
        });
        let parent = issue.parent.clone().map(|parent| {
            let selector = format!("plan-detail-parent-{parent}");
            div().flex().gap(px(4.0)).child("parent").child(
                issue_press(selector, parent.clone(), cx)
                    .text_color(gpui::rgb(t.periwinkle))
                    .child(parent),
            )
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.0))
            .gap_y(px(4.0))
            .text_size(ui_px(cx, SMALL_TEXT))
            .text_color(gpui::rgb(t.text_2))
            .driver_id(|| "plan-detail-meta".to_owned())
            .children(repo)
            .children(project)
            .children(issue.releases.iter().cloned())
            .children(labels)
            .children(issue.assignee.clone())
            .children(parent)
    }

    /// What starts a session on `issue` and Open in Linear, the form open on
    /// it, then a row per live session on it This PC lists.
    fn actions(
        &self,
        identifier: &str,
        issue: &PlanIssue,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        let sessions: Vec<AnyElement> = issue
            .session_ids
            .iter()
            .filter_map(|id| self.session_row(id, t, cx))
            .collect();
        let buttons = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .w_full()
            .children(self.start_buttons(identifier, issue, t, cx))
            .child(linear_button(
                "plan-detail-open-linear",
                "Open in Linear",
                &issue.url,
                t,
                cx,
            ));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.0))
            .w_full()
            .child(buttons)
            .children(self.start_form(identifier, t, cx))
            .children(sessions)
    }

    /// Live session `id`'s row: its glyph, label and status word, and Go to
    /// session when it has a terminal to go to.
    fn session_row(&self, id: &str, t: &UiTheme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.sidebar.session_on(&HostKey::Local, id)?;
        if !is_live(session) {
            return None;
        }
        let look = self.session_look(id, t)?;
        let go = can_attach(session).then(|| {
            let session_id = id.to_owned();
            state_button(&format!("plan-detail-session-{id}"), t, cx)
                .flex_none()
                .child("Go to session")
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.select_session_on(&HostKey::Local, &session_id, window, cx);
                }))
        });
        let name = format!("plan-detail-session-row-{id}");
        let row = div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .w_full()
            .text_size(ui_px(cx, SMALL_TEXT))
            .child(glyph_view(
                look.glyph,
                GlyphSize::Leaf,
                &format!("{name}-glyph"),
                t,
            ))
            .child(truncating(&format!("{name}-label"), StyledText::new(look.label)).flex_1())
            .child(
                div()
                    .flex_none()
                    .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                    .text_color(gpui::rgb(state_colour(look.glyph.shape, t)))
                    .child(look.word),
            )
            .children(go)
            .driver_id(move || name);
        Some(row.into_any_element())
    }

    /// The sections `held` has content for, in order.
    fn sections(&self, held: &HeldDetail, scene: &Scene<'_>, cx: &mut Context<Self>) -> Vec<Div> {
        let t = &scene.t;
        let blocked = held.waits().map(|waits| blocked_view(&waits, scene, cx));
        let description =
            held.description.as_ref().map(|prose| {
                section("plan-detail-description", "Description", None, t, cx)
                    .child(self.prose_view("plan-detail-description", prose, t, cx))
            });
        let children = held.children_done().map(|done| {
            let rows: Vec<_> = held
                .children
                .iter()
                .map(|child| child_row(child, t, cx))
                .collect();
            section("plan-detail-sub-issues", "Sub-issues", Some(done), t, cx).children(rows)
        });
        let comments = (held.comment_count > 0).then(|| self.comments_view(held, scene, cx));
        [blocked, description, children, comments]
            .into_iter()
            .flatten()
            .collect()
    }

    /// The newest comments, then Read all in Linear when there are more.
    fn comments_view(&self, held: &HeldDetail, scene: &Scene<'_>, cx: &mut Context<Self>) -> Div {
        let t = &scene.t;
        let rows: Vec<Div> = held
            .comments
            .iter()
            .enumerate()
            .map(|(ix, comment)| self.comment_view(ix, comment, scene, cx))
            .collect();
        let read_all = held.more_comments().then(|| {
            let url = &held.issue.url;
            linear_button("plan-detail-read-all", "Read all in Linear", url, t, cx)
        });
        let count = held.comment_count.to_string();
        section("plan-detail-comments", "Comments", Some(count), t, cx)
            .children(rows)
            .children(read_all)
    }

    /// Comment `ix`: its author and age over its body.
    fn comment_view(
        &self,
        ix: usize,
        comment: &HeldComment,
        scene: &Scene<'_>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &scene.t;
        let id = format!("plan-detail-comment-{ix}");
        let age = text::ago(comment.created_at, scene.now);
        let tag = format!("{id}={} · {age}", comment.author);
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(4.0))
            .when(ix > 0, |row| {
                row.pt(px(8.0)).border_t_1().border_color(gpui::rgb(t.line))
            })
            .child(
                div()
                    .flex()
                    .gap(px(7.0))
                    .text_size(ui_px(cx, SMALL_TEXT))
                    .driver_id(move || tag)
                    .child(
                        div()
                            .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                            .child(comment.author.clone()),
                    )
                    .child(div().text_color(gpui::rgb(t.subtle)).child(age)),
            )
            .child(self.prose_view(&id, &comment.body, t, cx))
    }

    /// `prose`'s rows, named `id` in their selectors.
    fn prose_view(&self, id: &str, prose: &Prose, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let frame = div().w_full().text_color(gpui::rgb(t.text_2));
        match prose {
            Prose::Plain(words) => frame.child(words.clone()),
            Prose::Rendered(doc) => {
                let font = &self.sidebar.ui_state().terminal_font;
                let painter = Painter::new(
                    ui_text_size(cx),
                    id.to_owned(),
                    LinkRoute::Plan,
                    (font.family.as_deref(), font.size),
                    t,
                );
                frame.flex().flex_col().children(
                    (0..doc.row_count()).map(|ix| render_row(doc, &painter, ix, 0.0, 0.0)),
                )
            }
        }
    }
}

/// Notes where the tab's body was laid out; a change redraws after the
/// frame, since gpui drops a notify made while it draws.
pub(super) fn room_probe(cx: &mut Context<RootView>) -> impl IntoElement {
    let root = cx.entity();
    canvas(
        move |bounds, _, cx| {
            let room = PlanRoom {
                width: bounds.size.width / px(1.0),
                right: bounds.right() / px(1.0),
            };
            let moved = root.update(cx, |this, _| {
                let differs = |held: f32, now: f32| (held - now).abs() > 0.5;
                let moved = this.plan_ui.room.is_none_or(|held| {
                    differs(held.width, room.width) || differs(held.right, room.right)
                });
                if moved {
                    this.plan_ui.room = Some(room);
                }
                moved
            });
            if moved {
                cx.defer(move |cx| root.update(cx, |_, cx| cx.notify()));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Carries out a pending scroll to the Start form it is laid over. Drawn in
/// the form, it runs once the pane's body has been laid out in this frame and
/// moves the body's `handle` so the form's bottom shows, its top kept at or
/// below the body's top; the redraw after the frame applies it.
pub(super) fn reveal_probe(handle: &ScrollHandle, cx: &mut Context<RootView>) -> impl IntoElement {
    let root = cx.entity();
    let handle = handle.clone();
    canvas(
        move |form, _, cx| {
            let pending = root.update(cx, |this, _| mem::take(&mut this.plan_ui.reveal_start));
            if pending && reveal(&handle, form) {
                cx.defer(move |cx| root.update(cx, |_, cx| cx.notify()));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Scrolls `handle`'s content up by what brings `form`'s bottom into its
/// view, no further than puts its top at the view's top; whether it moved.
fn reveal(handle: &ScrollHandle, form: Bounds<Pixels>) -> bool {
    let body = handle.bounds();
    let shift = (form.bottom() - body.bottom()).min(form.top() - body.top());
    if shift <= px(0.0) {
        return false;
    }
    let offset = handle.offset();
    handle.set_offset(point(offset.x, offset.y - shift));
    true
}

/// The identifier, then what is `known` of its state and priority, and the
/// close button.
fn header_line(
    identifier: &str,
    known: Option<&PlanIssue>,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Div {
    let state = known.and_then(|issue| issue.state.as_ref()).map(|state| {
        let tag = format!("plan-detail-state={}", state.name);
        div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .min_w(px(0.0))
            .child(issue_dot(parse_color(&state.color), t))
            .child(state.name.clone())
            .driver_id(move || tag)
    });
    let mark = known
        .and_then(|issue| text::priority_mark(issue.priority))
        .map(|mark| priority_mark_view(mark, t, cx));
    let priority = known
        .map(|issue| issue.priority_label.clone())
        .filter(|label| !label.is_empty());
    let hover = t.text;
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .w_full()
        .text_size(ui_px(cx, SMALL_TEXT))
        .text_color(gpui::rgb(t.text_2))
        .child(
            div()
                .flex_none()
                .font_family(DEFAULT_FAMILY)
                .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                .text_color(gpui::rgb(t.text))
                .child(identifier.to_owned()),
        )
        .children(state)
        .children(mark)
        .children(priority)
        .child(div().flex_1())
        .child(
            div()
                .id("plan-detail-close")
                .driver_id(|| "plan-detail-close".to_owned())
                .flex_none()
                .px(px(6.0))
                .text_color(gpui::rgb(t.subtle))
                .cursor_pointer()
                .hover(move |style| style.text_color(gpui::rgb(hover)))
                .tooltip(tooltip("Close"))
                .child("✕")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_plan_detail(window, cx);
                })),
        )
}

fn title_view(issue: &PlanIssue, cx: &mut Context<RootView>) -> Div {
    let tag = format!("plan-detail-title={}", issue.title);
    div()
        .w_full()
        .text_size(ui_px(cx, TITLE_TEXT))
        .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
        .driver_id(move || tag)
        .child(issue.title.clone())
}

fn loading_line(t: &UiTheme) -> Div {
    div()
        .text_color(gpui::rgb(t.subtle))
        .driver_id(|| "plan-detail-loading".to_owned())
        .child(LOADING)
}

fn error_line(words: &str, t: &UiTheme) -> Div {
    let tag = format!("plan-detail-error={words}");
    div()
        .w_full()
        .text_color(gpui::rgb(t.danger))
        .driver_id(move || tag)
        .child(words.to_owned())
}

/// A section's box, tagged `selector` and, with a `note` beside its title, by
/// that note.
fn section(
    selector: &'static str,
    title: &'static str,
    note: Option<String>,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Div {
    let note = note.map(|note| {
        let tag = format!("{selector}={note}");
        div()
            .text_color(gpui::rgb(t.subtle))
            .driver_id(move || tag)
            .child(note)
    });
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(6.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(gpui::rgb(t.line))
        .bg(gpui::rgb(t.ground))
        .driver_id(|| selector.to_owned())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(ui_px(cx, SMALL_TEXT))
                .child(
                    div()
                        .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                        .child(title),
                )
                .children(note),
        )
}

/// The issues this one waits on, then its note and the note's age.
fn blocked_view(waits: &Waits<'_>, scene: &Scene<'_>, cx: &mut Context<RootView>) -> Div {
    let t = &scene.t;
    let blockers: Vec<_> = waits
        .blockers
        .iter()
        .map(|blocker| {
            let selector = format!("plan-detail-blocker-{}", blocker.identifier);
            issue_row(selector, blocker, None, t, cx)
        })
        .collect();
    let on = (!blockers.is_empty()).then(|| {
        div()
            .text_size(ui_px(cx, SMALL_TEXT))
            .text_color(gpui::rgb(t.danger))
            .child("Waits on")
    });
    let note = waits.note.map(|note| {
        let age = waits.noted_at.map(|at: DateTime<Utc>| {
            div()
                .text_size(ui_px(cx, SMALL_TEXT))
                .text_color(gpui::rgb(t.subtle))
                .child(text::ago(at, scene.now))
        });
        div()
            .w_full()
            .driver_id(|| "plan-detail-note".to_owned())
            .child(note.to_owned())
            .children(age)
    });
    section("plan-detail-blocked", "Blocked", None, t, cx)
        .children(on)
        .children(blockers)
        .children(note)
}

fn child_row(child: &PlanIssueRef, t: &UiTheme, cx: &mut Context<RootView>) -> Stateful<Div> {
    let selector = format!("plan-detail-child-{}", child.identifier);
    let mark = column_mark(child.column.as_ref(), t);
    issue_row(selector, child, Some(mark), t, cx)
}

/// A row naming `issue` that selects it: its `mark`, identifier and title.
fn issue_row(
    selector: String,
    issue: &PlanIssueRef,
    mark: Option<Div>,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let (hover, title_id) = (t.hover, format!("{selector}-title"));
    issue_press(selector, issue.identifier.clone(), cx)
        .flex()
        .items_center()
        .gap(px(7.0))
        .w_full()
        .py(px(2.0))
        .rounded(px(4.0))
        .text_size(ui_px(cx, SMALL_TEXT))
        .hover(move |style| style.bg(gpui::rgb(hover)))
        .children(mark)
        .child(
            div()
                .flex_none()
                .font_family(DEFAULT_FAMILY)
                .text_color(gpui::rgb(t.periwinkle))
                .child(issue.identifier.clone()),
        )
        .child(truncating(&title_id, StyledText::new(issue.title.clone())).flex_1())
}

/// A press target tagged `selector` that selects `identifier` in the pane.
fn issue_press(selector: String, identifier: String, cx: &mut Context<RootView>) -> Stateful<Div> {
    div()
        .id(SharedString::from(selector.clone()))
        .driver_id(move || selector)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.select_plan_issue(&identifier, window, cx);
        }))
}

/// A sub-issue's state: a disc in its column's colour, or a ring while it is
/// not started.
fn column_mark(column: Option<&PlanColumn>, t: &UiTheme) -> Div {
    let fill = match column {
        Some(PlanColumn::Doing) => Some(t.working),
        Some(PlanColumn::Blocked) => Some(t.danger),
        Some(PlanColumn::Done) => Some(t.lilac),
        _ => None,
    };
    div()
        .flex_none()
        .size(px(MARK))
        .rounded_full()
        .border_1()
        .border_color(gpui::rgb(fill.unwrap_or(t.subtle)))
        .when_some(fill, |mark, fill| mark.bg(gpui::rgb(fill)))
}

/// A button that opens the issue at `url` in Linear.
fn linear_button(
    selector: &str,
    label: &'static str,
    url: &str,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let url = url.to_owned();
    state_button(selector, t, cx)
        .child(label)
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.open_issue_link(&url, &HostKey::Local, window, cx);
        }))
}
