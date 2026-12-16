//! The Plan tab on the root view: its open or focus, the `OpenPlanTab`
//! requests out and the tab one of them waits to activate, and the tab's
//! body.

use gpui::{AnyElement, Context, Window, prelude::*};
use protocol::{ClientMessage, DaemonMessage, TabContent};

use crate::RootView;
use crate::driver_id::DriverId as _;
use crate::grid_view::muted_note;
use crate::notices::ToastKind;
use crate::target::HostKey;
use crate::ui_theme::theme;

/// The toast an `OpenPlanTab` the daemon refused raises.
const OPEN_FAILED_TITLE: &str = "Couldn't open Plan";

/// What the tab says while no board has arrived.
const LOADING_TEXT: &str = "Loading the plan…";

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

    /// Folds a Plan tab open's answer in; returns whether nothing else is
    /// owed it.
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
            _ => false,
        }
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

    /// For This PC, forgets the open requests, as the connection leaves that
    /// daemon.
    pub(crate) fn reset_plan_for_target(&mut self, host: &HostKey) {
        if *host == HostKey::Local {
            self.plan_opens.reset();
        }
    }
}

/// The Plan tab's body.
pub(crate) fn plan_tab_element(cx: &mut Context<RootView>) -> AnyElement {
    let t = theme(cx);
    muted_note(crate::fonts::ui_text_size(cx), LOADING_TEXT, &t)
        .driver_id(|| "plan-loading".to_owned())
        .into_any_element()
}
