//! The bookkeeping of one kind of tab open: the requests out and the tab one
//! of them waits to activate. The Costs, Dashboard, Follow and Plan tabs each
//! keep one.

use std::collections::HashSet;
use std::time::Instant;

use crate::diff_tab::PENDING_ACTIVATE_TTL;

/// The open requests out, and the tab one of them waits to activate.
#[derive(Debug)]
pub(crate) struct TabOpens {
    /// What every request id starts with, before its number.
    prefix: &'static str,
    next_open: u64,
    /// The request ids the daemon has not answered.
    sent: HashSet<String>,
    /// A tab the daemon named before its `TabUpdated` arrived, and when.
    pending: Option<(String, Instant)>,
}

impl TabOpens {
    /// No request out; ids read `{prefix}-{n}`.
    pub(crate) fn new(prefix: &'static str) -> Self {
        Self {
            prefix,
            next_open: 0,
            sent: HashSet::new(),
            pending: None,
        }
    }

    /// A fresh request id, recorded as sent.
    pub(crate) fn open_id(&mut self) -> String {
        self.next_open += 1;
        let id = format!("{}-{}", self.prefix, self.next_open);
        self.sent.insert(id.clone());
        id
    }

    /// The daemon's answer: the tab to activate now, when this client asked
    /// for it and the tab list already holds it (`known`). A tab the list
    /// does not hold yet waits for its `TabUpdated`; another client's open
    /// is ignored.
    pub(crate) fn opened(
        &mut self,
        id: &str,
        tab_id: &str,
        known: bool,
        now: Instant,
    ) -> Option<String> {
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
    pub(crate) fn take_ready(
        &mut self,
        known: impl Fn(&str) -> bool,
        now: Instant,
    ) -> Option<String> {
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

    /// Whether `id` is a request of this client, which is forgotten.
    pub(crate) fn failed(&mut self, id: &str) -> bool {
        self.sent.remove(id)
    }

    /// A new connection: no answer to an old request will come.
    pub(crate) fn reset(&mut self) {
        self.sent.clear();
        self.pending = None;
    }
}
