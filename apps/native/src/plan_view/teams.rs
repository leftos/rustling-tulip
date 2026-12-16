//! The repos with no Linear team: the header's chip, the menu that picks one
//! for each, and a saved team's pill menu that forgets it.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{
    AnyElement, ClickEvent, Context, Div, Keystroke, MouseDownEvent, Pixels, Point, SharedString,
    Stateful, StyledText, Window, anchored, deferred, div, prelude::*, px,
};
use protocol::ClientMessage;

use super::{Scene, pill_frame};
use crate::RootView;
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::fonts::{ui_px, ui_text_size};
use crate::notices::ToastKind;
use crate::session_menu::{MENU_MAX_SHARE, menu_frame, menu_item, muted_row};
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};

/// The team menu's width, in px.
const TEAM_MENU_WIDTH: f32 = 300.0;
/// What the team menu says before the host's team keys arrived.
const NO_KEYS: &str = "This host has not read its Linear teams yet.";
/// The toast a forget the daemon refused raises.
const FORGET_FAILED_TITLE: &str = "Couldn't forget the repo's Linear team";
/// The toast a save refused while its menu is closed raises.
const SAVE_FAILED_TITLE: &str = "Couldn't save the repo's Linear team";

/// Which of the header's menus is open.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MenuKind {
    /// The repos with no team.
    Teams,
    /// The pill of this repo, whose team is saved.
    Pill(String),
}

#[derive(Debug)]
struct PlanMenu {
    kind: MenuKind,
    at: Point<Pixels>,
    max_height: Pixels,
}

/// A team picked for a repo that the board does not show yet.
#[derive(Debug, PartialEq, Eq)]
enum Save {
    /// Sent under this request id.
    Pending(String),
    /// Refused with this message.
    Refused(String),
}

/// The header's open menu and the team saves under way, in memory only.
#[derive(Debug, Default)]
pub(crate) struct TeamsUi {
    menu: Option<PlanMenu>,
    /// Each picked repo's save, by repo id.
    saves: BTreeMap<String, Save>,
    /// The ids of the forgets in flight.
    forgets: BTreeSet<String>,
}

impl TeamsUi {
    /// Forgets every save and forget under way; an open menu stays.
    pub(crate) fn forget(&mut self) {
        self.saves.clear();
        self.forgets.clear();
    }

    /// Ends the save of every repo not in `without_team` any more.
    pub(crate) fn settle(&mut self, without_team: &[&str]) {
        self.saves
            .retain(|repo, _| without_team.contains(&repo.as_str()));
    }

    /// Whether the menu that lists the repos with no team is open.
    fn lists_repos(&self) -> bool {
        let menu = self.menu.as_ref();
        menu.is_some_and(|menu| menu.kind == MenuKind::Teams)
    }

    /// Marks the save sent under `id` refused; returns whether there is one.
    fn save_refused(&mut self, id: &str, message: &str) -> bool {
        let save = self
            .saves
            .values_mut()
            .find(|save| matches!(save, Save::Pending(sent) if sent == id));
        match save {
            Some(save) => {
                *save = Save::Refused(message.to_owned());
                true
            }
            None => false,
        }
    }
}

impl RootView {
    /// Whether one of the Plan header's menus is open.
    #[must_use]
    pub fn plan_menu_open(&self) -> bool {
        self.plan_ui.teams.menu.is_some()
    }

    /// Opens the header's `kind` menu at `at`, taking the keyboard so Esc
    /// reaches it; an earlier refusal is dropped.
    fn open_plan_menu(
        &mut self,
        kind: MenuKind,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let teams = &mut self.plan_ui.teams;
        teams
            .saves
            .retain(|_, save| matches!(save, Save::Pending(_)));
        teams.menu = Some(PlanMenu {
            kind,
            at,
            max_height: window.viewport_size().height * MENU_MAX_SHARE,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    fn close_plan_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.plan_ui.teams.menu.take().is_some() {
            self.focus_active_pane(window, cx);
            cx.notify();
        }
    }

    /// Closes a header menu whose tab, repos or saved team are gone.
    pub(crate) fn drop_stale_plan_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.plan_ui.teams.menu else {
            return;
        };
        let store = &self.plan_ui.store;
        let has_rows = match &menu.kind {
            MenuKind::Teams => !store.without_team().is_empty(),
            MenuKind::Pill(repo) => store.team_saved(repo),
        };
        if !has_rows || !self.plan_active() {
            self.close_plan_menu(window, cx);
        }
    }

    /// While a header menu is open it has every key, so no dialog opens
    /// under it: Esc closes it. Returns whether it took `ks`.
    pub(crate) fn on_plan_menu_key(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.plan_menu_open() {
            return false;
        }
        if ks.key == "escape" {
            self.close_plan_menu(window, cx);
        }
        true
    }

    /// Saves `team_key` as `repo_id`'s Linear team on This PC, or forgets
    /// the saved one; returns the request's id.
    fn send_repo_team(&self, repo_id: &str, team_key: Option<String>) -> String {
        let id = crate::new_request_id();
        self.send_to(
            &HostKey::Local,
            ClientMessage::SetRepoLinearTeam {
                repo_id: repo_id.to_owned(),
                team_key,
                request_id: Some(id.clone()),
            },
        );
        id
    }

    fn pick_repo_team(&mut self, repo_id: &str, team_key: &str, cx: &mut Context<Self>) {
        let id = self.send_repo_team(repo_id, Some(team_key.to_owned()));
        let saves = &mut self.plan_ui.teams.saves;
        saves.insert(repo_id.to_owned(), Save::Pending(id));
        cx.notify();
    }

    fn forget_repo_team(&mut self, repo_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.send_repo_team(repo_id, None);
        self.plan_ui.teams.forgets.insert(id);
        self.close_plan_menu(window, cx);
    }

    /// Ends the team save or forget sent under `id`, refused with
    /// `message`, which the save's row shows while its menu is open and a
    /// toast otherwise; returns whether there was one.
    pub(crate) fn plan_team_refused(
        &mut self,
        id: &str,
        message: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let teams = &mut self.plan_ui.teams;
        let title = if teams.forgets.remove(id) {
            FORGET_FAILED_TITLE
        } else if !teams.save_refused(id, message) {
            return false;
        } else if teams.lists_repos() {
            return true;
        } else {
            SAVE_FAILED_TITLE
        };
        self.push_toast(ToastKind::Error, title, Some(message.to_owned()), cx);
        true
    }

    /// Opens `repo_id`'s pill menu at `at`, when its team is a saved one.
    pub(super) fn open_plan_pill_menu(
        &mut self,
        repo_id: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plan_ui.store.team_saved(repo_id) {
            self.open_plan_menu(MenuKind::Pill(repo_id.to_owned()), at, window, cx);
        }
    }

    /// The layers of the sidebar's row menus, then the Plan header's menu's.
    pub(crate) fn sidebar_and_plan_menu_layers(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut layers = self.sidebar_menu_layers(cx);
        layers.extend(self.plan_menu_layer(cx).into_iter().flatten());
        layers
    }

    /// The open header menu over a layer that keeps a click outside it from
    /// reaching what lies beneath.
    fn plan_menu_layer(&self, cx: &mut Context<Self>) -> Option<[AnyElement; 2]> {
        let menu = self.plan_ui.teams.menu.as_ref()?;
        let t = theme(cx);
        let (id, rows) = match &menu.kind {
            MenuKind::Teams => ("plan-team-menu", self.team_rows(&t, cx)),
            MenuKind::Pill(repo) => ("plan-pill-menu", vec![forget_row(repo, &t, cx)]),
        };
        let frame = menu_frame(
            ui_text_size(cx),
            id,
            &self.menu_focus,
            menu.max_height,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.close_plan_menu(window, cx);
                cx.stop_propagation();
            }),
            &t,
        )
        .w(px(TEAM_MENU_WIDTH))
        .children(rows);
        let backdrop = div().absolute().top_0().left_0().size_full().occlude();
        let panel = anchored().position(menu.at).snap_to_window().child(frame);
        Some([
            backdrop.into_any_element(),
            deferred(panel).with_priority(1).into_any_element(),
        ])
    }

    /// One row per repo with no team, or why none can be picked yet.
    fn team_rows(&self, t: &UiTheme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let keys = self
            .linear_contexts
            .get(&HostKey::Local)
            .map_or(&[][..], crate::links::IssueContext::team_keys);
        if keys.is_empty() {
            let line = muted_row(NO_KEYS, t).driver_id(|| "plan-team-none".to_owned());
            return vec![line.into_any_element()];
        }
        self.plan_ui
            .store
            .without_team()
            .into_iter()
            .map(|repo| self.team_row(repo, keys, t, cx))
            .collect()
    }

    /// `repo_id`'s row: its name, then its team keys to pick from, with a
    /// refused save's message, or that the pick is being saved.
    fn team_row(
        &self,
        repo_id: &str,
        keys: &[String],
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = self
            .sidebar
            .repos()
            .iter()
            .find(|repo| repo.id == repo_id)
            .map_or_else(|| repo_id.to_owned(), |repo| repo.name.clone());
        let save = self.plan_ui.teams.saves.get(repo_id);
        let picker = match save {
            Some(Save::Pending(_)) => saving_view(repo_id, t),
            _ => team_picker(repo_id, keys, t, cx),
        };
        let refusal = match save {
            Some(Save::Refused(message)) => {
                let tag = format!("plan-team-error-{repo_id}={message}");
                let line = div()
                    .text_size(ui_px(cx, 11.5))
                    .text_color(gpui::rgb(t.danger_text))
                    .driver_id(move || tag)
                    .child(message.clone());
                Some(line)
            }
            _ => None,
        };
        let selector = format!("plan-team-row-{repo_id}");
        let name_id = format!("{selector}-name");
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(5.0))
            .px(px(8.0))
            .py(px(6.0))
            .driver_id(move || selector)
            .child(truncating(&name_id, StyledText::new(name)))
            .child(picker)
            .children(refusal)
            .into_any_element()
    }
}

/// The chip that counts the repos with no team and opens their menu;
/// `None` when every repo has one.
pub(super) fn no_team_chip(scene: &Scene<'_>, cx: &mut Context<RootView>) -> Option<Stateful<Div>> {
    let count = scene.columns.without_team.len();
    if count == 0 {
        return None;
    }
    let label = format!("{count} with no team");
    let tag = format!("plan-no-team={label}");
    let chip = pill_frame("plan-no-team".to_owned(), false, &scene.t, cx)
        .text_color(gpui::rgb(scene.t.subtle))
        .child(div().driver_id(move || tag).child(label))
        .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
            this.open_plan_menu(MenuKind::Teams, event.position(), window, cx);
        }));
    Some(chip)
}

fn saving_view(repo_id: &str, t: &UiTheme) -> Div {
    let selector = format!("plan-team-saving-{repo_id}");
    div()
        .text_color(gpui::rgb(t.muted))
        .driver_id(move || selector)
        .child("Saving…")
}

/// The team keys `repo_id` can read, each a chip that saves it.
fn team_picker(repo_id: &str, keys: &[String], t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    let chips: Vec<_> = keys
        .iter()
        .map(|key| {
            let selector = format!("plan-team-{repo_id}-{key}");
            let (repo, picked) = (repo_id.to_owned(), key.clone());
            pill_frame(selector, false, t, cx)
                .child(SharedString::from(key.clone()))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.pick_repo_team(&repo, &picked, cx);
                }))
        })
        .collect();
    div().flex().flex_wrap().gap(px(5.0)).children(chips)
}

fn forget_row(repo_id: &str, t: &UiTheme, cx: &mut Context<RootView>) -> AnyElement {
    let repo = repo_id.to_owned();
    menu_item(
        "plan-forget-team",
        "Forget this repo's Linear team",
        false,
        t,
    )
    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
        this.forget_repo_team(&repo, window, cx);
    }))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_ends_once_its_repo_has_a_team_and_a_refusal_keeps_its_message() {
        let mut ui = TeamsUi::default();
        ui.saves
            .insert("a".to_owned(), Save::Pending("q1".to_owned()));
        ui.saves
            .insert("b".to_owned(), Save::Pending("q2".to_owned()));
        assert!(!ui.save_refused("other", "no"));
        assert!(ui.save_refused("q2", "disk full"));
        assert!(!ui.save_refused("q2", "again"), "already ended");
        ui.settle(&["a", "b"]);
        assert_eq!(ui.saves["a"], Save::Pending("q1".to_owned()));
        assert_eq!(ui.saves["b"], Save::Refused("disk full".to_owned()));
        ui.settle(&["b"]);
        assert!(!ui.saves.contains_key("a"));
    }
}
