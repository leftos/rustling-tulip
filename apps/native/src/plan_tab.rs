//! The Plan tab on the root view: its open or focus, the `OpenPlanTab`
//! requests out and the tab one of them waits to activate, the watch on This
//! PC's board and the board it keeps, and the tab's saved filter. Its body
//! is drawn by [`crate::plan_view`], whose modules also hold the Backlog
//! column's requests, the issue detail's and the header's team menus.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gpui::{Context, Task, Window};
use protocol::{ClientMessage, DaemonMessage, TabContent};

use crate::RootView;
use crate::connection::Connection;
use crate::notices::ToastKind;
use crate::plan::{BacklogAnswer, GroupKey, PlanFilter, PlanStatus, PlanStore};
use crate::plan_detail::PlanDetailUi;
use crate::plan_view::backlog::BacklogUi;
use crate::plan_view::detail::PlanRoom;
use crate::plan_view::start::StartForm;
use crate::plan_view::teams::TeamsUi;
use crate::repo_remove::is_live;
use crate::scrollbar::Scrollbar;
use crate::sidebar::DashboardView;
use crate::target::HostKey;

/// The toast an `OpenPlanTab` the daemon refused raises.
const OPEN_FAILED_TITLE: &str = "Couldn't open Plan";
/// How often the tab repaints while it shows, so its ages count up.
const REPAINT_INTERVAL: Duration = Duration::from_secs(60);

/// The Plan tab's own state, in memory only.
#[derive(Default)]
pub(crate) struct PlanUi {
    /// The last board and backlogs This PC's daemon sent.
    pub(crate) store: PlanStore,
    /// Whether `WatchPlan { on: true }` was the last one sent on This PC's
    /// connection.
    watching: bool,
    /// The To do groups that show every card.
    pub(crate) expanded: BTreeSet<GroupKey>,
    /// Repaints the tab every minute while it shows.
    timer: Option<Task<()>>,
    /// The Backlog column's switch and requests.
    pub(crate) backlog: BacklogUi,
    /// The header's team menus and the saves under way.
    pub(crate) teams: TeamsUi,
    /// The issue the docked pane shows, its request and its detail.
    pub(crate) detail: PlanDetailUi,
    /// The pane's scroll, at the top for each new selection.
    pub(crate) detail_scroll: Scrollbar,
    /// Whether the form last opened waits to be scrolled into the pane's
    /// view once it is laid out; a new selection drops it.
    pub(crate) reveal_start: bool,
    /// The forms open to start a session, by the identifier the pane had
    /// selected, which an issue that moved team no longer has. Each
    /// stays until the user closes it or its session arrives.
    pub(crate) starts: BTreeMap<String, StartForm>,
    /// Where the tab's body was last drawn.
    pub(crate) room: Option<PlanRoom>,
}

impl PlanUi {
    /// Forgets everything the daemon sent and every request out to it; what the
    /// user typed stays.
    fn forget_daemon(&mut self) {
        self.store.clear();
        self.watching = false;
        self.backlog.forget();
        self.teams.forget();
        self.detail.forget();
    }
}

impl RootView {
    /// The listed Plan tab's id, if there is one this client has not asked
    /// to close.
    pub(crate) fn plan_tab_id(&self) -> Option<&str> {
        let closing = self.tabs.closing();
        self.tabs
            .tabs()
            .iter()
            .find(|tab| matches!(tab.content, TabContent::Plan) && !closing.contains(&tab.id))
            .map(|tab| tab.id.as_str())
    }

    /// Whether the active tab is the Plan tab.
    #[must_use]
    pub fn plan_active(&self) -> bool {
        self.tabs
            .active_id()
            .and_then(|id| self.tabs.tab(id))
            .is_some_and(|tab| matches!(tab.content, TabContent::Plan))
    }

    /// Whether This PC's daemon has sent a board, or the reason it has none.
    #[must_use]
    pub fn plan_board_known(&self) -> bool {
        self.plan_ui.store.status() != PlanStatus::Loading
    }

    /// Shows the listed Plan tab, or asks This PC's daemon for one when none
    /// is listed.
    pub fn open_or_focus_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drag = None;
        if let Some(tab_id) = self.plan_tab_id().map(str::to_owned) {
            self.tabs.activate(&tab_id);
            self.after_tabs_change(window, cx);
            return;
        }
        let id = self.plan_opens.open_id();
        self.send_to(&HostKey::Local, ClientMessage::OpenPlanTab { id });
        cx.notify();
    }

    /// Opens or focuses the Plan tab on `repo_id` with Active only off, saving
    /// that filter.
    pub(crate) fn open_plan_on_repo(
        &mut self,
        repo_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filter = PlanFilter {
            repo: Some(repo_id.to_owned()),
            active_only: false,
            ..self.sidebar.plan_filter().clone()
        };
        self.set_plan_filter(filter, cx);
        self.open_or_focus_plan(window, cx);
    }

    /// Folds a Plan tab open's answer in, and the refusal of a backlog or
    /// detail request or a team save; returns whether nothing else is owed it.
    pub(crate) fn on_plan_tab_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if *host != HostKey::Local {
            return false;
        }
        match msg {
            DaemonMessage::PlanTabOpened { id, tab_id } => {
                let known = self.tabs.tab(tab_id).is_some();
                if let Some(tab_id) = self.plan_opens.opened(id, tab_id, known, (self.now)()) {
                    self.tabs.activate(&tab_id);
                    self.after_tabs_change(window, cx);
                }
                true
            }
            DaemonMessage::Error {
                message,
                request_id: Some(id),
                ..
            } if self.plan_opens.failed(id) => {
                tracing::warn!("the daemon could not open the Plan tab: {message}");
                self.push_toast(
                    ToastKind::Error,
                    OPEN_FAILED_TITLE,
                    Some(message.clone()),
                    cx,
                );
                true
            }
            DaemonMessage::Error {
                message,
                request_id: Some(id),
                ..
            } if self.plan_request_refused(id, message, cx) => true,
            DaemonMessage::PlanBoard { .. } => {
                self.drop_stale_plan_menu(window, cx);
                false
            }
            _ => false,
        }
    }

    /// Ends the backlog or detail request or team save sent under `id`, refused with
    /// `message`; returns whether there was one.
    fn plan_request_refused(&mut self, id: &str, message: &str, cx: &mut Context<Self>) -> bool {
        let refused = self.plan_backlog_refused(id, message)
            || self.plan_detail_refused(id, message)
            || self.plan_team_refused(id, message, cx);
        if refused {
            tracing::warn!("the daemon refused a Plan request: {message}");
            cx.notify();
        }
        refused
    }

    /// Activates the tab an `OpenPlanTab` named before the tab list held it,
    /// once it does.
    pub(crate) fn activate_pending_plan_tab(&mut self) {
        let now = (self.now)();
        let tabs = &self.tabs;
        let ready = self
            .plan_opens
            .take_ready(|tab_id| tabs.tab(tab_id).is_some(), now);
        if let Some(tab_id) = ready {
            self.tabs.activate(&tab_id);
        }
    }

    /// For This PC, forgets the open requests, the board, the backlogs and
    /// the watch, as the connection leaves that daemon; sends nothing.
    pub(crate) fn reset_plan_for_target(&mut self, host: &HostKey) {
        if *host == HostKey::Local {
            self.plan_opens.reset();
            self.plan_ui.forget_daemon();
        }
    }

    /// Whether This PC's connection is open and lists the Plan board.
    pub(crate) fn plan_supported(&self) -> bool {
        self.conn_of(&HostKey::Local)
            .is_some_and(|conn| conn.supports(protocol::FEATURE_PLAN_BOARD))
    }

    /// Whether This PC's daemon serves the board as far as this client
    /// knows: only an open connection says that it does not.
    pub(crate) fn plan_served(&self) -> bool {
        let open = self
            .conn_of(&HostKey::Local)
            .is_some_and(Connection::is_open);
        !open || self.plan_supported()
    }

    /// Whether something on screen draws the board: the Plan tab, or the
    /// Dashboard's By repo lanes.
    fn plan_board_shown(&self) -> bool {
        self.plan_active()
            || (self.dashboard_active() && self.sidebar.dashboard_view() == DashboardView::ByRepo)
    }

    /// Sends `WatchPlan` when whether the board is wanted (the Plan tab or
    /// the Dashboard's By repo view is active and This PC serves it) differs
    /// from the last one sent, and keeps the Plan tab's ages repainting while
    /// that tab is active. A daemon that does not serve the board leaves
    /// nothing of an earlier one behind.
    pub(crate) fn sync_plan_watch(&mut self, cx: &mut Context<Self>) {
        let supported = self.plan_supported();
        if !supported {
            self.plan_ui.forget_daemon();
        }
        let on = self.plan_board_shown() && supported;
        if on != self.plan_ui.watching {
            self.plan_ui.watching = on;
            self.send_to(&HostKey::Local, ClientMessage::WatchPlan { on });
        }
        if !self.plan_active() {
            self.plan_ui.timer = None;
        } else if self.plan_ui.timer.is_none() {
            self.arm_plan_repaint(cx);
        }
        self.sync_plan_backlog();
        self.sync_plan_detail();
    }

    fn arm_plan_repaint(&mut self, cx: &mut Context<Self>) {
        self.plan_ui.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REPAINT_INTERVAL).await;
            // Fails only when the view is gone, and the tab with it.
            this.update(cx, Self::repaint_plan).ok();
        }));
    }

    /// The timer fired: repaint the ages, ask for what an open Backlog
    /// column holds too long and go again while the tab is still the active
    /// one.
    fn repaint_plan(&mut self, cx: &mut Context<Self>) {
        if !self.plan_active() {
            self.plan_ui.timer = None;
            return;
        }
        self.sync_plan_backlog();
        cx.notify();
        self.arm_plan_repaint(cx);
    }

    /// Keeps the board and the backlog and detail answers This PC sent; another host's
    /// are ignored.
    pub(crate) fn on_plan_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) {
        if *host != HostKey::Local {
            return;
        }
        match msg {
            DaemonMessage::PlanBoard { board } => {
                self.plan_ui.store.set_board(board.clone());
                self.plan_ui
                    .teams
                    .settle(&self.plan_ui.store.without_team());
                self.sync_plan_backlog();
                self.sync_plan_detail();
                cx.notify();
            }
            DaemonMessage::PlanBacklog {
                request_id: Some(id),
                issues,
                fetched_at,
                stale,
                ..
            } => {
                let answer = BacklogAnswer {
                    issues: issues.clone(),
                    fetched_at: *fetched_at,
                    stale: *stale,
                    received: (self.now)(),
                };
                self.on_plan_backlog(id, answer);
                cx.notify();
            }
            DaemonMessage::PlanIssueDetail {
                request_id: Some(id),
                detail,
            } => {
                self.on_plan_detail(id, detail);
                cx.notify();
            }
            _ => {}
        }
    }

    /// The repos This PC's live sessions work in, by id.
    pub(crate) fn plan_live_repos(&self) -> BTreeSet<String> {
        self.sidebar
            .local_sessions()
            .iter()
            .filter(|session| is_live(session))
            .flat_map(|session| &session.members)
            .map(|member| member.repo_id.clone())
            .collect()
    }

    /// Shows the board through `filter`, saving it when it changed.
    pub(crate) fn set_plan_filter(&mut self, filter: PlanFilter, cx: &mut Context<Self>) {
        if self.sidebar.set_plan_filter(filter) {
            self.save_ui();
        }
        self.sync_plan_backlog();
        cx.notify();
    }

    /// Shows every card of To do group `key`, or its first few again.
    pub(crate) fn toggle_plan_group(&mut self, key: &GroupKey) {
        if !self.plan_ui.expanded.remove(key) {
            self.plan_ui.expanded.insert(key.clone());
        }
    }
}
