//! The Costs tab's open flow on the root view: the Dashboard header
//! figure's open or focus, the `OpenCostsTab` requests out and the tab one
//! of them waits to activate. A copy of the Dashboard's (`dashboard_tab`).

use std::collections::HashSet;
use std::time::Instant;

use gpui::{Context, Window};
use protocol::{ClientMessage, DaemonMessage, TabContent};

use crate::RootView;
use crate::diff_tab::PENDING_ACTIVATE_TTL;
use crate::notices::ToastKind;
use crate::target::HostKey;

/// The toast an `OpenCostsTab` the daemon refused raises.
const OPEN_FAILED_TITLE: &str = "Couldn't open Costs";

/// The `OpenCostsTab`s out, and the tab one of them waits to activate.
#[derive(Debug, Default)]
pub(crate) struct CostsOpens {
    next_open: u64,
    /// The `OpenCostsTab` ids the daemon has not answered.
    sent: HashSet<String>,
    /// A tab the daemon named before its `TabUpdated` arrived, and when.
    pending: Option<(String, Instant)>,
}

impl CostsOpens {
    /// A fresh `OpenCostsTab` id, recorded as sent.
    fn open_id(&mut self) -> String {
        self.next_open += 1;
        let id = format!("costs-open-{}", self.next_open);
        self.sent.insert(id.clone());
        id
    }

    /// `CostsTabOpened`: the tab to activate now, when this client asked
    /// for it and the tab list already holds it (`known`). A tab the list
    /// does not hold yet waits for its `TabUpdated`; another client's open
    /// is ignored.
    fn opened(&mut self, id: &str, tab_id: &str, known: bool, now: Instant) -> Option<String> {
        if !self.sent.remove(id) {
            return None;
        }
        if known {
            self.pending = None;
            return Some(tab_id.to_owned());
        }
        self.pending = Some((tab_id.to_owned(), now));
        None
    }

    /// The waiting tab, once `known` says the tab list holds it; one that
    /// waited [`PENDING_ACTIVATE_TTL`] is dropped instead.
    fn take_ready(&mut self, known: impl Fn(&str) -> bool, now: Instant) -> Option<String> {
        let (tab_id, at) = self.pending.as_ref()?;
        if now.saturating_duration_since(*at) >= PENDING_ACTIVATE_TTL {
            self.pending = None;
            return None;
        }
        if !known(tab_id) {
            return None;
        }
        self.pending.take().map(|(tab_id, _)| tab_id)
    }

    /// Whether `id` is an `OpenCostsTab` of this client, which is
    /// forgotten.
    fn failed(&mut self, id: &str) -> bool {
        self.sent.remove(id)
    }

    /// A new connection: no answer to an old request will come.
    pub(crate) fn reset(&mut self) {
        self.sent.clear();
        self.pending = None;
    }
}

impl RootView {
    /// The listed Costs tab's id, if there is one this client has not asked
    /// to close.
    pub(crate) fn costs_tab_id(&self) -> Option<&str> {
        let closing = self.tabs.closing();
        self.tabs
            .tabs()
            .iter()
            .find(|tab| matches!(tab.content, TabContent::Costs) && !closing.contains(&tab.id))
            .map(|tab| tab.id.as_str())
    }

    /// Whether the active tab is the Costs tab.
    #[must_use]
    pub fn costs_active(&self) -> bool {
        self.tabs
            .active_id()
            .and_then(|id| self.tabs.tab(id))
            .is_some_and(|tab| matches!(tab.content, TabContent::Costs))
    }

    /// The Dashboard header's cost figure: shows the listed Costs tab, or
    /// asks This PC's daemon for one when none is listed.
    pub fn open_or_focus_costs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drag = None;
        if let Some(tab_id) = self.costs_tab_id().map(str::to_owned) {
            self.tabs.activate(&tab_id);
            self.after_tabs_change(window, cx);
            return;
        }
        let id = self.costs_opens.open_id();
        self.send_to(&HostKey::Local, ClientMessage::OpenCostsTab { id });
        cx.notify();
    }

    /// Folds a Costs tab open's answer in; returns whether nothing else is
    /// owed it.
    pub(crate) fn on_costs_tab_message(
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
            DaemonMessage::CostsTabOpened { id, tab_id } => {
                let known = self.tabs.tab(tab_id).is_some();
                if let Some(tab_id) = self.costs_opens.opened(id, tab_id, known, (self.now)()) {
                    self.tabs.activate(&tab_id);
                    self.after_tabs_change(window, cx);
                }
                true
            }
            DaemonMessage::Error {
                message,
                request_id: Some(id),
                ..
            } if self.costs_opens.failed(id) => {
                tracing::warn!("the daemon could not open the Costs tab: {message}");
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

    /// Activates the tab an `OpenCostsTab` named before the tab list held
    /// it, once it does.
    pub(crate) fn activate_pending_costs_tab(&mut self) {
        let now = (self.now)();
        let tabs = &self.tabs;
        let ready = self
            .costs_opens
            .take_ready(|tab_id| tabs.tab(tab_id).is_some(), now);
        if let Some(tab_id) = ready {
            self.tabs.activate(&tab_id);
        }
    }

    /// Forgets `host`'s costs and, for This PC, the open requests, as the
    /// connection leaves that daemon; an All hosts round asking `host`
    /// starts again.
    pub(crate) fn reset_costs_for_target(&mut self, host: &HostKey) {
        if *host == HostKey::Local {
            self.costs_opens.reset();
        }
        self.costs_ui.forget(host);
        self.costs_host_reset(host);
    }
}
