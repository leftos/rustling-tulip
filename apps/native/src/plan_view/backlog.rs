//! The Plan board's Backlog column: the header chip that opens it, the
//! requests for each shown team's backlog, the teams Linear's read failed
//! for, and the column itself. The answers live in [`crate::plan::PlanStore`].

use std::collections::{BTreeMap, BTreeSet};

use gpui::{AnyElement, ClickEvent, Context, Div, Stateful, div, prelude::*, px};
use protocol::{ClientMessage, PlanIssue};

use super::text;
use super::{Column, Scene, pill_frame, state_button};
use crate::RootView;
use crate::driver_id::DriverId as _;
use crate::plan::{PlanBacklogView, PlanStatus};
use crate::target::HostKey;
use crate::ui_theme::UiTheme;

/// What the column says while it waits for its first answer.
const LOADING: &str = "Loading the backlog…";
/// What the column says when every shown team answered with no issue.
const EMPTY: &str = "The backlog is empty";

/// The Backlog column's switch and its requests, in memory only.
#[derive(Debug, Default)]
pub(crate) struct BacklogUi {
    open: bool,
    /// The team each request in flight asks for, by request id.
    pending: BTreeMap<String, String>,
    /// Why each refused team's backlog could not be read, by team key.
    errors: BTreeMap<String, String>,
}

impl BacklogUi {
    /// Opens the column or closes it, which drops the errors, so a refused
    /// team is asked again on the next opening.
    fn toggle(&mut self) {
        self.open = !self.open;
        if !self.open {
            self.errors.clear();
        }
    }

    /// Whether `team` may be asked: no request of its own in flight and no
    /// refusal kept.
    fn may_ask(&self, team: &str) -> bool {
        !self.errors.contains_key(team) && self.pending.values().all(|asked| asked != team)
    }

    /// Ends request `id`, answered, and returns its team; `None` for an id
    /// not in flight.
    fn answered(&mut self, id: &str) -> Option<String> {
        self.pending.remove(id)
    }

    /// Ends request `id`, refused with `message`; returns whether it was in
    /// flight.
    fn refused(&mut self, id: &str, message: &str) -> bool {
        let Some(team) = self.pending.remove(id) else {
            return false;
        };
        // A column closed meanwhile keeps no error.
        if self.open {
            self.errors.insert(team, message.to_owned());
        }
        true
    }

    /// Forgets every request and error; the column stays as it is.
    pub(crate) fn forget(&mut self) {
        self.pending.clear();
        self.errors.clear();
    }

    /// What the column says under its cards for the `shown` teams.
    fn lines(&self, shown: &[&str], view: &PlanBacklogView<'_>) -> BacklogLines {
        let held = !view.issues.is_empty();
        let waits = |team: &&str| !self.errors.contains_key(*team);
        let loading = view.unanswered.iter().any(waits);
        let messages: BTreeSet<&str> = shown
            .iter()
            .filter_map(|team| self.errors.get(*team))
            .map(String::as_str)
            .collect();
        let error = (!messages.is_empty()).then(|| {
            let messages: Vec<&str> = messages.into_iter().collect();
            format!("The backlog could not be read: {}", messages.join("; "))
        });
        BacklogLines {
            loading,
            empty: !held && !loading && error.is_none(),
            error,
        }
    }
}

/// The lines under the Backlog column's cards.
#[derive(Debug, PartialEq, Eq)]
struct BacklogLines {
    loading: bool,
    error: Option<String>,
    empty: bool,
}

impl RootView {
    /// Whether the Backlog column is open.
    pub(super) fn plan_backlog_open(&self) -> bool {
        self.plan_ui.backlog.open
    }

    /// Whether every team the Plan filter shows has answered with its
    /// backlog.
    #[must_use]
    pub fn plan_backlog_known(&self) -> bool {
        let (filter, live) = (self.sidebar.plan_filter(), self.plan_live_repos());
        let store = &self.plan_ui.store;
        !store.teams_shown(filter, &live).is_empty()
            && store.backlog(filter, &live).unanswered.is_empty()
    }

    /// Opens the Backlog column, asking for what it shows, or closes it.
    pub fn toggle_plan_backlog(&mut self, cx: &mut Context<Self>) {
        self.plan_ui.backlog.toggle();
        self.sync_plan_backlog();
        cx.notify();
    }

    /// While the open column is on screen over a board, asks This PC for
    /// each shown team's backlog it lacks or holds too long.
    pub(crate) fn sync_plan_backlog(&mut self) {
        let on_screen = self.plan_ui.backlog.open && self.plan_active() && self.plan_supported();
        let has_board = matches!(
            self.plan_ui.store.status(),
            PlanStatus::Fresh { .. }
                | PlanStatus::Stale {
                    fetched_at: Some(_),
                    ..
                }
        );
        if !on_screen || !has_board {
            return;
        }
        let (filter, live) = (self.sidebar.plan_filter(), self.plan_live_repos());
        let due = self.plan_ui.store.backlog_due(filter, &live, (self.now)());
        let teams: Vec<String> = due
            .into_iter()
            .filter(|team| self.plan_ui.backlog.may_ask(team))
            .map(str::to_owned)
            .collect();
        for team_key in teams {
            let id = crate::new_request_id();
            let pending = &mut self.plan_ui.backlog.pending;
            pending.insert(id.clone(), team_key.clone());
            self.send_to(
                &HostKey::Local,
                ClientMessage::GetPlanBacklog {
                    team_key,
                    request_id: Some(id),
                },
            );
        }
    }

    /// Asks again for every shown team whose backlog could not be read.
    fn retry_plan_backlog(&mut self, cx: &mut Context<Self>) {
        let (filter, live) = (self.sidebar.plan_filter(), self.plan_live_repos());
        for team in self.plan_ui.store.teams_shown(filter, &live) {
            self.plan_ui.backlog.errors.remove(team);
        }
        self.sync_plan_backlog();
        cx.notify();
    }

    /// Keeps the answer to backlog request `id`; one not in flight is
    /// ignored.
    pub(crate) fn on_plan_backlog(&mut self, id: &str, answer: crate::plan::BacklogAnswer) {
        if let Some(team) = self.plan_ui.backlog.answered(id) {
            self.plan_ui.store.keep_backlog(team, answer);
        }
    }

    /// Ends backlog request `id`, refused with `message`; returns whether it
    /// was in flight.
    pub(crate) fn plan_backlog_refused(&mut self, id: &str, message: &str) -> bool {
        self.plan_ui.backlog.refused(id, message)
    }

    /// The chip that opens the Backlog column, with the count once every
    /// shown team answered.
    pub(super) fn backlog_chip(&self, scene: &Scene<'_>, cx: &mut Context<Self>) -> Stateful<Div> {
        let count = self
            .plan_backlog_known()
            .then_some(scene.backlog.issues.len());
        let label = text::backlog_label(count);
        let tag = format!("plan-backlog={label}");
        pill_frame(
            "plan-backlog".to_owned(),
            self.plan_backlog_open(),
            &scene.t,
            cx,
        )
        .child(div().driver_id(move || tag).child(label))
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_plan_backlog(cx)))
    }

    /// The Backlog column while it is open.
    pub(super) fn backlog_column(
        &self,
        scene: &Scene<'_>,
        cx: &mut Context<Self>,
    ) -> Option<Column> {
        if !self.plan_backlog_open() {
            return None;
        }
        let view = &scene.backlog;
        let live = self.plan_live_repos();
        let shown = self
            .plan_ui
            .store
            .teams_shown(self.sidebar.plan_filter(), &live);
        let lines = self.plan_ui.backlog.lines(&shown, view);
        let issues: &[&PlanIssue] = &view.issues;
        let mut cards = self.plain_cards(issues, scene, cx);
        if lines.loading {
            cards.push(loading_view(&scene.t));
        }
        cards.extend(lines.error.map(|words| error_view(words, &scene.t, cx)));
        let known = !lines.loading && (!issues.is_empty() || lines.empty);
        Some(Column {
            name: "backlog",
            title: "Backlog",
            empty: EMPTY,
            rule: scene.t.faint,
            count: known.then_some(issues.len()),
            note: view
                .fetched_at
                .filter(|_| view.stale)
                .map(|at| text::old(at, scene.now)),
            cards,
        })
    }
}

fn loading_view(t: &UiTheme) -> AnyElement {
    div()
        .px(px(4.0))
        .text_color(gpui::rgb(t.subtle))
        .driver_id(|| "plan-backlog-loading".to_owned())
        .child(LOADING)
        .into_any_element()
}

/// Why a backlog could not be read, with Retry.
fn error_view(words: String, t: &UiTheme, cx: &mut Context<RootView>) -> AnyElement {
    let tag = format!("plan-backlog-error={words}");
    let retry = state_button("plan-backlog-retry", t, cx)
        .child("Retry")
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.retry_plan_backlog(cx)));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_start()
        .gap(px(6.0))
        .px(px(4.0))
        .child(
            div()
                .w_full()
                .text_color(gpui::rgb(t.danger))
                .driver_id(move || tag)
                .child(words),
        )
        .child(retry)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(unanswered: Vec<&str>) -> PlanBacklogView<'_> {
        PlanBacklogView {
            issues: Vec::new(),
            unanswered,
            stale: false,
            fetched_at: None,
        }
    }

    fn open_with(pending: &[(&str, &str)]) -> BacklogUi {
        BacklogUi {
            open: true,
            pending: pending
                .iter()
                .map(|(id, team)| ((*id).to_owned(), (*team).to_owned()))
                .collect(),
            errors: BTreeMap::new(),
        }
    }

    #[test]
    fn a_team_is_asked_once_and_not_after_a_refusal() {
        let mut ui = open_with(&[("q1", "RT")]);
        assert!(!ui.may_ask("RT"), "in flight");
        assert!(ui.may_ask("OT"));
        assert!(!ui.refused("other", "no"), "an id not in flight");
        assert!(ui.refused("q1", "no"));
        assert!(!ui.may_ask("RT"), "refused");
        ui.toggle();
        assert!(ui.may_ask("RT"), "closing drops the error");
    }

    #[test]
    fn the_lines_say_loading_then_the_error_or_empty() {
        let mut ui = open_with(&[("q1", "RT"), ("q2", "OT")]);
        let shown = ["RT", "OT"];
        let lines = ui.lines(&shown, &view(vec!["RT", "OT"]));
        assert_eq!(
            (lines.loading, lines.error, lines.empty),
            (true, None, false)
        );
        ui.refused("q1", "timed out");
        let lines = ui.lines(&shown, &view(vec!["RT", "OT"]));
        let error = Some("The backlog could not be read: timed out".to_owned());
        assert_eq!((lines.loading, lines.error.clone()), (true, error.clone()));
        ui.refused("q2", "timed out");
        let lines = ui.lines(&shown, &view(vec!["RT", "OT"]));
        assert_eq!((lines.loading, lines.error), (false, error), "said once");
        let lines = ui.lines(&["LT"], &view(Vec::new()));
        assert_eq!(
            (lines.loading, lines.error, lines.empty),
            (false, None, true)
        );
    }
}
