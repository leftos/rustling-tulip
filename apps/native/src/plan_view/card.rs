//! One card of the Plan board: the identifier line, the title and what its
//! column adds.

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, SharedString, Stateful, StyledText, div,
    prelude::*, px,
};
use protocol::{PlanColumn, PlanIssue};

use super::text::{self, PriorityMark, WaitLine};
use super::{Scene, repo_dot};
use crate::dashboard::DashboardRow;
use crate::dashboard_rows::state_word;
use crate::dashboard_view::state_colour;
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::fonts::{DEFAULT_FAMILY, ui_px, ui_weight};
use crate::sidebar::display_label;
use crate::status_glyph::{Glyph, GlyphSize, glyph_view};
use crate::target::HostKey;
use crate::ui_theme::UiTheme;
use crate::{RootView, tooltip};

/// How far a sub-issue's card sits in from its parent's, in px.
const NEST_INDENT: f32 = 12.0;
/// A card's small text: the identifier and the lines under the title.
const SMALL_TEXT: f32 = 11.5;
/// A priority bar's width, the first one's height and each next one's rise.
const BAR_WIDTH: f32 = 3.0;
const BAR_HEIGHT: f32 = 4.0;
const BAR_RISE: f32 = 2.5;

/// How a session on an issue is named and marked.
pub(super) struct SessionLook {
    pub(super) glyph: Glyph,
    pub(super) label: String,
    pub(super) word: String,
}

impl RootView {
    /// `issue`'s card, set in from its parent's when `nested`, its border lit
    /// while the detail shows it; a click shows the detail or closes it.
    pub(super) fn plan_card(
        &self,
        issue: &PlanIssue,
        nested: bool,
        scene: &Scene<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = scene.t;
        let selector = format!("plan-card-{}", issue.identifier);
        let done = issue.column == PlanColumn::Done;
        let selected = self.plan_ui.detail.selected() == Some(issue.identifier.as_str());
        let (edge, hover_edge) = if selected {
            (t.accent, t.accent)
        } else {
            (t.line, t.line_strong)
        };
        let identifier = issue.identifier.clone();
        div()
            .id(SharedString::from(selector.clone()))
            .driver_id(move || selector)
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(4.0))
            .px(px(9.0))
            .py(px(7.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(gpui::rgb(edge))
            .bg(gpui::rgb(t.surface))
            .cursor_pointer()
            .hover(move |style| style.border_color(gpui::rgb(hover_edge)))
            .when(nested, |card| card.ml(px(NEST_INDENT)))
            .when(done, |card| card.text_color(gpui::rgb(t.subtle)))
            .child(first_line(issue, scene, cx))
            .child(two_lines(issue.title.clone()))
            .children(self.card_extra(issue, scene, cx))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.toggle_plan_detail(&identifier, window, cx);
            }))
    }

    /// The lines `issue`'s column adds under its title.
    fn card_extra(
        &self,
        issue: &PlanIssue,
        scene: &Scene<'_>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        match issue.column {
            PlanColumn::Doing => self.session_lines(issue, &scene.t, cx),
            PlanColumn::Blocked => text::wait_line(issue.waits_on.as_ref())
                .map(|line| wait_view(line, &issue.identifier, &scene.t, cx))
                .into_iter()
                .collect(),
            PlanColumn::Done => issue
                .completed_at
                .map(|at| {
                    div()
                        .text_size(ui_px(cx, SMALL_TEXT))
                        .child(format!("done {}", text::ago(at, scene.now)))
                        .into_any_element()
                })
                .into_iter()
                .collect(),
            PlanColumn::Backlog | PlanColumn::Todo | PlanColumn::Unknown => Vec::new(),
        }
    }

    /// One line per session on `issue` This PC lists, up to
    /// [`text::LISTED`], then how many more there are.
    fn session_lines(
        &self,
        issue: &PlanIssue,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let known: Vec<&str> = issue
            .session_ids
            .iter()
            .map(String::as_str)
            .filter(|id| self.sidebar.session_on(&HostKey::Local, id).is_some())
            .collect();
        let mut lines: Vec<AnyElement> = known
            .iter()
            .take(text::LISTED)
            .filter_map(|id| self.session_line(&issue.identifier, id, t, cx))
            .collect();
        if let Some(more) = text::more_text(known.len()) {
            let selector = format!("plan-session-more-{}", issue.identifier);
            lines.push(
                div()
                    .text_size(ui_px(cx, SMALL_TEXT))
                    .text_color(gpui::rgb(t.subtle))
                    .driver_id(move || selector)
                    .child(more)
                    .into_any_element(),
            );
        }
        lines
    }

    /// This PC's session `id`: its sidebar glyph, its label and its status
    /// word; `None` when it is not listed.
    pub(super) fn session_look(&self, id: &str, t: &UiTheme) -> Option<SessionLook> {
        let session = self.sidebar.session_on(&HostKey::Local, id)?;
        let label = display_label(session, self.sidebar.label_agents(&HostKey::Local));
        let row = DashboardRow {
            session_id: id.to_owned(),
            container_name: String::new(),
            label: label.clone(),
            busy_excluded: session.busy_excluded,
        };
        let word = state_word(&self.dashboard_row_input(&row)?);
        Some(SessionLook {
            glyph: self.row_glyph(id, t),
            label,
            word,
        })
    }

    /// Session `id`'s line on `identifier`'s card: its sidebar glyph, its
    /// label and its status word.
    fn session_line(
        &self,
        identifier: &str,
        id: &str,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let SessionLook { glyph, label, word } = self.session_look(id, t)?;
        let name = format!("plan-session-{identifier}-{id}");
        let tag = format!("{name}={label} · {word}");
        let glyph_id = format!("{name}-glyph");
        let text_id = format!("{name}-label");
        let line = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w(px(0.0))
            .text_size(ui_px(cx, SMALL_TEXT))
            .driver_id(move || name)
            .child(glyph_view(glyph, GlyphSize::Leaf, &glyph_id, t))
            .child(
                truncating(&text_id, StyledText::new(label))
                    .flex_1()
                    .text_color(gpui::rgb(t.text_2)),
            )
            .child(
                div()
                    .flex_none()
                    .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                    .text_color(gpui::rgb(state_colour(glyph.shape, t)))
                    .driver_id(move || tag)
                    .child(word),
            );
        Some(line.into_any_element())
    }
}

/// The identifier, the priority mark, a Doing card's state name and the
/// repo's dot.
fn first_line(issue: &PlanIssue, scene: &Scene<'_>, cx: &mut Context<RootView>) -> Div {
    let t = &scene.t;
    let state = issue
        .state
        .as_ref()
        .filter(|_| issue.column == PlanColumn::Doing)
        .map(|state| {
            let tag = format!("plan-state-{}={}", issue.identifier, state.name);
            let id = format!("plan-state-{}", issue.identifier);
            truncating(&id, StyledText::new(state.name.clone()))
                .text_color(gpui::rgb(t.subtle))
                .driver_id(move || tag)
        });
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .min_w(px(0.0))
        .text_size(ui_px(cx, SMALL_TEXT))
        .child(
            div()
                .flex_none()
                .font_family(DEFAULT_FAMILY)
                .text_color(gpui::rgb(t.subtle))
                .child(issue.identifier.clone()),
        )
        .children(priority_view(issue, t, cx))
        .children(state)
        .child(div().flex_1())
        .child(repo_dot(scene.team_accent(&issue.team_key), t))
}

/// `issue`'s priority mark, named by its tooltip.
fn priority_view(
    issue: &PlanIssue,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Option<Stateful<Div>> {
    let mark = text::priority_mark(issue.priority)?;
    let selector = format!("plan-priority-{}", issue.identifier);
    Some(
        div()
            .id(SharedString::from(selector.clone()))
            .driver_id(move || selector)
            .flex()
            .flex_none()
            .when(!issue.priority_label.is_empty(), |mark| {
                mark.tooltip(tooltip(issue.priority_label.clone()))
            })
            .child(priority_mark_view(mark, t, cx)),
    )
}

/// Priority `mark`: a bold `!`, or three bars.
pub(super) fn priority_mark_view(
    mark: PriorityMark,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Div {
    let frame = div().flex().flex_none();
    match mark {
        PriorityMark::Urgent => frame
            .font_weight(ui_weight(cx, FontWeight::BOLD))
            .text_color(gpui::rgb(t.danger))
            .child("!"),
        PriorityMark::Bars(lit) => {
            let (on, off) = (t.text_2, t.line_strong);
            frame
                .items_end()
                .gap(px(1.5))
                .children([0_u8, 1, 2].map(|at| {
                    div()
                        .w(px(BAR_WIDTH))
                        .h(px(BAR_HEIGHT + BAR_RISE * f32::from(at)))
                        .rounded(px(1.0))
                        .bg(gpui::rgb(if at < lit { on } else { off }))
                }))
        }
    }
}

/// Why `identifier` waits: its blockers in the danger colour, or its note.
fn wait_view(
    line: WaitLine,
    identifier: &str,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let selector = format!("plan-waits-{identifier}");
    let (colour, words) = match line {
        WaitLine::Blockers(words) => (t.danger, words),
        WaitLine::Note(words) => (t.text_2, words),
    };
    two_lines(words)
        .text_size(ui_px(cx, SMALL_TEXT))
        .text_color(gpui::rgb(colour))
        .driver_id(move || selector)
        .into_any_element()
}

/// `words` over at most two lines, ending in `…` when cut.
fn two_lines(words: String) -> Div {
    div()
        .min_w(px(0.0))
        .overflow_hidden()
        .text_ellipsis()
        .line_clamp(2)
        .child(words)
}
