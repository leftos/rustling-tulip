//! The form in the issue detail that starts a session on the issue: its state
//! with the branch and prompt inputs, the clicks and keys that open, send and
//! close it, and its drawing. What it offers and sends is
//! [`crate::plan_start`]'s.

use gpui::{
    App, ClickEvent, Context, Div, Entity, Focusable as _, IntoElement, Stateful, Subscription,
    Window, div, prelude::*, px,
};
use protocol::{PlanIssue, RepoEntry, SpawnRequest};

use super::detail::{SMALL_TEXT, reveal_probe};
use super::{pill_frame, repo_dot, state_button};
use crate::RootView;
use crate::buttons::{ButtonSize, Layer, primary_button};
use crate::driver_id::DriverId as _;
use crate::fonts::{ui_px, ui_text_size, ui_weight_shift};
use crate::plan_start::{
    AgentLine, StartDraft, StartInputs, agent_line, chosen_repo, offer, waiting_note,
};
use crate::repo_remove::is_live;
use crate::spawns::OpenIn;
use crate::target::HostKey;
use crate::text_input::{TextChanged, TextInput, TextInputEvent};
use crate::ui_theme::UiTheme;

/// The prompt input's least and greatest height, in rows.
const PROMPT_MIN_ROWS: usize = 4;
const PROMPT_MAX_ROWS: usize = 10;

/// The drafts the detail's Start and Answer in a session buttons open on one
/// issue, each while its button is offered.
struct StartDrafts {
    start: Option<StartDraft>,
    answer: Option<StartDraft>,
}

/// One issue's open form, in memory only.
pub(crate) struct StartForm {
    /// The team key the issue belongs to.
    team: String,
    branch: Entity<TextInput>,
    prompt: Entity<TextInput>,
    /// The repo the user picked.
    repo: Option<String>,
    /// The request id of the last spawn sent; it is out while the pending
    /// spawns hold it.
    sent: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl StartForm {
    /// Whether one of the form's inputs has the keyboard.
    fn focused(&self, window: &Window, cx: &App) -> bool {
        [&self.branch, &self.prompt]
            .into_iter()
            .any(|input| input.focus_handle(cx).is_focused(window))
    }
}

impl RootView {
    /// The branch typed in the form opened while the pane showed `identifier`.
    #[must_use]
    pub fn plan_start_branch(&self, identifier: &str, cx: &App) -> Option<String> {
        let form = self.plan_ui.starts.get(identifier)?;
        Some(form.branch.read(cx).text().to_owned())
    }

    /// Whether a Start or Answer in a session form is open on `identifier`.
    #[must_use]
    pub fn plan_start_open(&self, identifier: &str) -> bool {
        self.plan_ui.starts.contains_key(identifier)
    }

    /// The prompt typed in the form opened while the pane showed `identifier`.
    #[must_use]
    pub fn plan_start_prompt(&self, identifier: &str, cx: &App) -> Option<String> {
        let form = self.plan_ui.starts.get(identifier)?;
        Some(form.prompt.read(cx).text().to_owned())
    }

    /// Opens the form `draft` fills for the pane's selected `identifier`, the
    /// keyboard in its prompt.
    fn open_plan_start(
        &mut self,
        identifier: &str,
        draft: &StartDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Set after the input is made, which selects the text it is made with.
        let branch = cx.new(|cx| {
            let mut input = TextInput::new("", "", cx);
            input.set_text(draft.branch.clone(), cx);
            input
        });
        let prompt = cx.new(|cx| {
            let mut input =
                TextInput::multi_line("", "", cx).with_rows(PROMPT_MIN_ROWS, PROMPT_MAX_ROWS);
            input.set_text(draft.prompt.clone(), cx);
            input
        });
        let mut subscriptions = watch_input(identifier, &branch, window, cx);
        subscriptions.extend(watch_input(identifier, &prompt, window, cx));
        prompt.focus_handle(cx).focus(window, cx);
        let form = StartForm {
            team: draft.team.clone(),
            branch,
            prompt,
            repo: None,
            sent: None,
            _subscriptions: subscriptions,
        };
        self.plan_ui.starts.insert(identifier.to_owned(), form);
        self.plan_ui.reveal_start = true;
        cx.notify();
    }

    /// Opens the form a press on Start, or with `answer` on Answer in a
    /// session, opens on the issue the pane shows; nothing when that button is
    /// not offered.
    pub fn open_plan_start_form(
        &mut self,
        answer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(identifier) = self.plan_ui.detail.selected().map(str::to_owned) else {
            return;
        };
        let Some(issue) = self.known_plan_issue(&identifier) else {
            return;
        };
        let drafts = self.start_drafts(&identifier, issue);
        let draft = if answer { drafts.answer } else { drafts.start };
        if let Some(draft) = draft {
            self.open_plan_start(&identifier, &draft, window, cx);
        }
    }

    /// Closes the form opened on selected `identifier`, giving the keyboard back to
    /// the active tab; returns whether there was one. A spawn it sent goes on.
    pub(super) fn close_plan_start(
        &mut self,
        identifier: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let closed = self.plan_ui.starts.remove(identifier).is_some();
        if closed {
            self.focus_active_pane(window, cx);
            cx.notify();
        }
        closed
    }

    /// Drops the form that sent spawn `request_id`, as its session arrives.
    pub(crate) fn drop_placed_plan_start(
        &mut self,
        request_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut starts = self.plan_ui.starts.iter();
        let placed = starts.find(|(_, form)| form.sent.as_deref() == Some(request_id));
        let Some((identifier, focused)) =
            placed.map(|(identifier, form)| (identifier.clone(), form.focused(window, cx)))
        else {
            return;
        };
        self.plan_ui.starts.remove(&identifier);
        if focused {
            self.focus_active_pane(window, cx);
        }
        cx.notify();
    }

    /// Gives the active tab the keyboard a form's input holds while that form
    /// is not drawn: the Plan tab does not show, or shows another issue.
    pub(crate) fn free_hidden_plan_start(&self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.plan_ui.detail.selected();
        let drawn = selected.filter(|_| self.plan_active() && self.plan_served());
        let mut starts = self.plan_ui.starts.iter();
        if starts.any(|(id, form)| drawn != Some(id.as_str()) && form.focused(window, cx)) {
            self.focus_active_pane(window, cx);
        }
    }

    /// Sends the spawn of the form opened on selected `identifier`, unless one is
    /// out or something is in its way.
    fn submit_plan_start(&mut self, identifier: &str, cx: &mut Context<Self>) {
        let Some(form) = self.plan_ui.starts.get(identifier) else {
            return;
        };
        if self.plan_start_out(form) {
            return;
        }
        let Ok(request) = self.plan_start_request(form, cx) else {
            return;
        };
        let id = self.spawn_on(&HostKey::Local, request, OpenIn::NewTab, cx);
        if let Some(form) = self.plan_ui.starts.get_mut(identifier) {
            form.sent = Some(id);
        }
        cx.notify();
    }

    /// Whether the spawn `form` sent waits for its reply.
    fn plan_start_out(&self, form: &StartForm) -> bool {
        form.sent
            .as_deref()
            .is_some_and(|id| self.spawns.host_of(id).is_some())
    }

    /// This PC's git repos that read team `team`, in the board's order.
    fn plan_start_repos(&self, team: &str) -> Vec<&RepoEntry> {
        let listed = self.sidebar.repos_of(&HostKey::Local);
        let ids = self.plan_ui.store.team_repo_ids(team);
        ids.into_iter()
            .filter_map(|id| listed.iter().find(|repo| repo.is_git && repo.id == id))
            .collect()
    }

    /// The one of `repos` that `form` starts in.
    fn plan_start_repo<'a>(
        &self,
        form: &StartForm,
        repos: &[&'a RepoEntry],
    ) -> Option<&'a RepoEntry> {
        let live = self.plan_live_repos();
        let store = &self.plan_ui.store;
        let teams = store.team_repos(self.sidebar.plan_filter(), &live);
        let named = teams.get(form.team.as_str()).copied();
        chosen_repo(repos, form.repo.as_deref(), named)
    }

    /// The spawn `form` would send now, or why it can send none.
    fn plan_start_request(&self, form: &StartForm, cx: &App) -> Result<SpawnRequest, &'static str> {
        let host = HostKey::Local;
        StartInputs {
            connected: self.plan_supported(),
            repo: self.plan_start_repo(form, &self.plan_start_repos(&form.team)),
            agents: self.sidebar.agents(&host),
            settings: self.mirrors_of(&host).map(|held| &held.agent_settings),
            branch: form.branch.read(cx).text(),
            prompt: form.prompt.read(cx).text(),
        }
        .request()
    }

    /// The drafts Start and Answer in a session open on `issue`, each while
    /// its button is offered; neither while a form is open on `identifier`.
    fn start_drafts(&self, identifier: &str, issue: &PlanIssue) -> StartDrafts {
        if self.plan_start_open(identifier) {
            return StartDrafts {
                start: None,
                answer: None,
            };
        }
        let mut sessions = issue
            .session_ids
            .iter()
            .filter_map(|id| self.sidebar.session_on(&HostKey::Local, id));
        let note = waiting_note(issue);
        let repos = !self.plan_start_repos(&issue.team_key).is_empty();
        let offer = offer(&issue.column, sessions.any(is_live), note.is_some(), repos);
        StartDrafts {
            start: offer.start.then(|| StartDraft::start(issue)),
            answer: note
                .filter(|_| offer.answer)
                .map(|note| StartDraft::answer(issue, note)),
        }
    }

    /// Start and Answer in a session, as `issue` offers them; neither while its
    /// form is open.
    pub(super) fn start_buttons(
        &self,
        identifier: &str,
        issue: &PlanIssue,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let drafts = self.start_drafts(identifier, issue);
        let start = drafts.start.map(|draft| {
            let button = compact_primary("plan-detail-start", true, t, cx).child("Start");
            opens_form(button, identifier, draft, cx)
        });
        let answer = drafts.answer.map(|draft| {
            let button = state_button("plan-detail-answer", t, cx).child("Answer in a session");
            opens_form(button, identifier, draft, cx)
        });
        start.into_iter().chain(answer).collect()
    }

    /// The form opened on selected `identifier`; the first time it is drawn
    /// after it opens, it scrolls the pane to show it.
    pub(super) fn start_form(
        &self,
        identifier: &str,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let form = self.plan_ui.starts.get(identifier)?;
        let request = self.plan_start_request(form, cx);
        let out = self.plan_start_out(form);
        let line = request
            .as_ref()
            .ok()
            .and_then(|request| agent_line(request, self.sidebar.agents(&HostKey::Local)));
        let repo = self.start_repo_row(identifier, form, t, cx);
        let branch = field("plan-start-branch", &form.branch, t);
        let prompt = field("plan-start-prompt", &form.prompt, t);
        let reveal = self.plan_ui.reveal_start;
        let handle = self.plan_ui.detail_scroll.handle();
        let view = div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(gpui::rgb(t.line))
            .bg(gpui::rgb(t.ground))
            .driver_id(|| "plan-start".to_owned())
            .children(repo.map(|repo| labelled("Repo", repo, t, cx)))
            .child(labelled("New worktree on branch", branch, t, cx))
            .children(line.map(|line| labelled("Agent", agent_view(line, t), t, cx)))
            .child(labelled("Prompt", prompt, t, cx))
            .children(request.as_ref().err().map(|words| problem_view(words, t)))
            .child(form_buttons(identifier, request.is_ok(), out, t, cx))
            .when(reveal, |view| view.child(reveal_probe(handle, cx)));
        Some(view)
    }

    /// The repo `form` starts in, or a chip per repo when there are more to
    /// pick from; none without a repo.
    fn start_repo_row(
        &self,
        identifier: &str,
        form: &StartForm,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let repos = self.plan_start_repos(&form.team);
        let chosen = self.plan_start_repo(form, &repos)?;
        let dot = |repo: &RepoEntry| {
            let accent = self.sidebar.repo_accent(&HostKey::Local, &repo.id);
            repo_dot(accent, t)
        };
        let name = |repo: &RepoEntry| div().min_w(px(0.0)).child(repo.name.clone());
        let row = div().flex().flex_wrap().items_center().gap(px(5.0));
        if repos.len() == 1 {
            return Some(row.flex_nowrap().child(dot(chosen)).child(name(chosen)));
        }
        Some(row.children(repos.into_iter().map(|repo| {
            let (issue, id) = (identifier.to_owned(), repo.id.clone());
            let selector = format!("plan-start-repo-{id}");
            pill_frame(selector, repo.id == chosen.id, t, cx)
                .max_w_full()
                .child(dot(repo))
                .child(name(repo))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(form) = this.plan_ui.starts.get_mut(&issue) {
                        form.repo = Some(id.clone());
                        cx.notify();
                    }
                }))
        })))
    }
}

/// Follows `input` of the form opened on selected `identifier`: its submit sends the
/// form, its cancel closes it, and an edit redraws it.
fn watch_input(
    identifier: &str,
    input: &Entity<TextInput>,
    window: &mut Window,
    cx: &mut Context<RootView>,
) -> Vec<Subscription> {
    let key = identifier.to_owned();
    let keys = RootView::subscribe_in_window(
        window,
        cx,
        input,
        move |this, _, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Submit => this.submit_plan_start(&key, cx),
            TextInputEvent::Cancel => {
                this.close_plan_start(&key, window, cx);
            }
        },
    );
    let edits = RootView::subscribe_in_window(window, cx, input, |_, _, _: &TextChanged, _, cx| {
        cx.notify();
    });
    vec![keys, edits]
}

/// `button`, opening the form `draft` fills.
fn opens_form(
    button: Stateful<Div>,
    identifier: &str,
    draft: StartDraft,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let identifier = identifier.to_owned();
    button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
        this.open_plan_start(&identifier, &draft, window, cx);
    }))
}

fn compact_primary(
    selector: &str,
    enabled: bool,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let (offset, shift) = (ui_text_size(cx), ui_weight_shift(cx));
    let size = ButtonSize::Compact;
    primary_button(offset, shift, selector, size, enabled, Layer::Base, t)
}

/// `content` under its `label`.
fn labelled(
    label: &'static str,
    content: impl IntoElement,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Div {
    let label = div()
        .text_size(ui_px(cx, SMALL_TEXT))
        .text_color(gpui::rgb(t.subtle))
        .child(label);
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(4.0))
        .child(label)
        .child(content)
}

/// `input` in its frame, tagged `selector`.
fn field(selector: &'static str, input: &Entity<TextInput>, t: &UiTheme) -> Div {
    div()
        .driver_id(|| selector.to_owned())
        .w_full()
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(gpui::rgb(t.border))
        .child(input.clone())
}

/// The agent line, in the danger colour when the permission prompts are
/// bypassed.
fn agent_view(line: AgentLine, t: &UiTheme) -> Div {
    let tag = format!("plan-start-agent={}", line.text);
    div()
        .w_full()
        .driver_id(move || tag)
        .when(line.bypass, |view| view.text_color(gpui::rgb(t.danger)))
        .child(line.text)
}

fn problem_view(words: &'static str, t: &UiTheme) -> Div {
    div()
        .w_full()
        .text_color(gpui::rgb(t.danger))
        .driver_id(|| format!("plan-start-problem={words}"))
        .child(words)
}

/// Start session, which a click sends while the form is `ready` and no spawn is
/// `out`, and Cancel.
fn form_buttons(
    identifier: &str,
    ready: bool,
    out: bool,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Div {
    let (send, cancel) = (identifier.to_owned(), identifier.to_owned());
    let enabled = ready && !out;
    let label = if out { "Starting…" } else { "Start session" };
    let start = compact_primary("plan-start-session", enabled, t, cx)
        .child(
            div()
                .driver_id(|| format!("plan-start-session={label}"))
                .child(label),
        )
        .when(enabled, |button| {
            button.on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if crate::activating_press::raised_the_window(event) {
                    return;
                }
                this.submit_plan_start(&send, cx);
            }))
        });
    let cancel = state_button("plan-start-cancel", t, cx)
        .child("Cancel")
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.close_plan_start(&cancel, window, cx);
        }));
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(start)
        .child(cancel)
}
