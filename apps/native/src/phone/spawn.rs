//! The phone's spawn form without its drawing: the desktop form's fields,
//! the pickers pushed over it, the spawn it sends and the reply that lands
//! that spawn or refuses it.

use std::collections::HashMap;
use std::time::Instant;

use protocol::{ClientMessage, DaemonMessage};

use crate::spawn_form::{
    BranchCache, Control, FormInputs, HostInputs, ListField, Outcome, ShareButton, SpawnForm,
    Submission, Target,
};
use crate::target::HostKey;

/// Whether the phone's spawn form or its tracker reads `msg`: a session's
/// update only when it echoes a request id.
pub(crate) fn spawn_reads(msg: &DaemonMessage) -> bool {
    matches!(
        msg,
        DaemonMessage::Branches { .. }
            | DaemonMessage::RepoFetched { .. }
            | DaemonMessage::Worktrees { .. }
            | DaemonMessage::WorktreesRootSnapshot { .. }
            | DaemonMessage::SpawnPreview { .. }
            | DaemonMessage::WorkspaceSpawnPreview { .. }
            | DaemonMessage::EnvNames { .. }
            | DaemonMessage::BranchNameSuggestion { .. }
            | DaemonMessage::Repos { .. }
            | DaemonMessage::Workspaces { .. }
            | DaemonMessage::SessionUpdated {
                request_id: Some(_),
                ..
            }
            | DaemonMessage::Error { .. }
            | DaemonMessage::ActionFailed { .. }
            | DaemonMessage::Welcome { .. }
    )
}

/// What the page shows in place of the form when no host offers a repo or
/// workspace to spawn into.
pub(crate) const NO_REPOS_NOTE: &str = "No repo on any host yet. Add one from the desktop app.";
/// What the page says when the host a spawn went to dropped before it
/// answered.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the page's Spawn button sends through it once its submit lands"
    )
)]
pub(crate) const HOST_DROPPED_LINE: &str =
    "The host disconnected before it answered. The session may still appear on Home.";

/// A page of the spawn form: the form itself, or a picker pushed over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpawnPage {
    Form,
    Target,
    Existing,
    Branch,
    Base,
}

/// What Back does on the spawn form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackStep {
    /// A picker closed; the page under it shows.
    Pop,
    /// The form itself closes.
    Close,
}

/// Which text field of the phone's form an edit came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Field {
    Branch,
    Base,
    /// An agent's text or model field, by its id.
    Option(String),
    Args,
    EnvKey(usize),
    EnvValue(usize),
    /// The Target picker's search field.
    TargetQuery,
}

impl Field {
    /// The control of the form the field is.
    pub(crate) fn control(&self) -> Control {
        match self {
            Self::Branch => Control::Branch,
            Self::Base => Control::Base,
            Self::Option(id) => Control::FieldText(id.clone()),
            Self::Args => Control::Args,
            Self::EnvKey(index) => Control::EnvKey(*index),
            Self::EnvValue(index) => Control::EnvValue(*index),
            Self::TargetQuery => Control::TargetField,
        }
    }
}

/// What a press on the phone's form asks of the page.
#[derive(Debug)]
pub(crate) enum Step {
    /// The page stays; these go to the form's host.
    Stay(Vec<ClientMessage>),
    /// The picked worktree is in use: the share confirm opened.
    ConfirmShare,
    /// Send this spawn.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    Send(Box<Submission>),
}

impl Step {
    /// The phone's step for the form's `outcome`: the phone has no Close
    /// control (Back closes the page), so a close stays.
    fn of(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Stay(messages) => Self::Stay(messages),
            Outcome::Close => Self::Stay(Vec::new()),
            Outcome::ConfirmShare => Self::ConfirmShare,
            Outcome::Spawn(submission) => Self::Send(submission),
        }
    }
}

/// The phone's spawn form: the form, the pickers pushed over it, the spawn
/// out and the refusal it last got.
pub(crate) struct PhoneSpawn {
    form: SpawnForm,
    stack: Vec<SpawnPage>,
    replies: SpawnReplies,
    error: Option<String>,
    out: Option<(HostKey, String)>,
}

impl PhoneSpawn {
    /// The form over `inputs` and the requests its target needs, or `None`
    /// when no host offers anything to spawn into.
    pub(crate) fn open(
        inputs: FormInputs<'_>,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Option<(Self, Vec<ClientMessage>)> {
        let (form, messages) = SpawnForm::open(inputs, cache, now)?;
        let spawn = Self {
            form,
            stack: Vec::new(),
            replies: SpawnReplies::default(),
            error: None,
            out: None,
        };
        Some((spawn, messages))
    }

    /// The form the page draws.
    pub(crate) fn form(&self) -> &SpawnForm {
        &self.form
    }

    /// The host the form's target is on, which its requests go to.
    pub(crate) fn host(&self) -> &HostKey {
        self.form.host()
    }

    /// The page on top: a picker, else the form.
    pub(crate) fn page(&self) -> SpawnPage {
        self.stack.last().copied().unwrap_or(SpawnPage::Form)
    }

    /// Pushes a picker over the page on top, opening the list it shows.
    pub(crate) fn push(&mut self, page: SpawnPage) {
        match page {
            SpawnPage::Target => {
                self.form.open_target_list_with("");
            }
            SpawnPage::Branch => self.form.open_list(ListField::Branch),
            SpawnPage::Base => self.form.open_list(ListField::Base),
            SpawnPage::Form | SpawnPage::Existing => {}
        }
        self.stack.push(page);
    }

    /// Back: closes the picker on top, and the list it showed, else the
    /// form.
    pub(crate) fn back(&mut self) -> BackStep {
        let Some(page) = self.stack.pop() else {
            return BackStep::Close;
        };
        match page {
            SpawnPage::Target => {
                self.form.close_target_list();
            }
            SpawnPage::Branch => self.form.close_list(ListField::Branch),
            SpawnPage::Base => self.form.close_list(ListField::Base),
            SpawnPage::Form | SpawnPage::Existing => {}
        }
        BackStep::Pop
    }

    /// A tap on row `index` of `list`: its text goes into the field, and an
    /// env value's name list closes.
    pub(crate) fn pick_list(&mut self, list: ListField, index: usize, cache: &mut BranchCache) {
        self.form.pick_list(list, index, cache);
        if matches!(list, ListField::EnvValue(_)) {
            self.form.close_list(list);
        }
    }

    /// The phone has no blur: an edit anywhere but an env value closes that
    /// value's open name list, and a value cleared closes its own.
    fn close_env_lists(&mut self, field: &Field, text: &str) {
        for index in 0..self.form.env_rows().len() {
            if *field != Field::EnvValue(index) || text.is_empty() {
                self.form.close_list(ListField::EnvValue(index));
            }
        }
    }

    /// The preview follows the form as it stands at `now`.
    pub(crate) fn follow_preview(&mut self, now: Instant) {
        self.form.follow_preview(now);
    }

    /// The preview request whose debounce ran out by `now`, if any.
    pub(crate) fn take_due_preview(&mut self, now: Instant) -> Option<ClientMessage> {
        self.form.take_due_preview(now)
    }

    /// A tap on `control`.
    pub(crate) fn press(
        &mut self,
        control: &Control,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Step {
        Step::of(self.form.press(control, cache, now))
    }

    /// The share confirm's answer: Launch anyway sends, Cancel returns to
    /// the form.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's share confirm answers through it once its submit lands"
        )
    )]
    pub(crate) fn answer_share(&mut self, button: ShareButton, cache: &mut BranchCache) -> Step {
        Step::of(self.form.answer_share(button, cache))
    }

    /// The user typed `text` in `field`.
    pub(crate) fn edit(&mut self, field: &Field, text: &str, cache: &mut BranchCache) {
        self.close_env_lists(field, text);
        match field {
            Field::Branch => self.form.edit_branch(text, cache),
            Field::Base => self.form.edit_base(text),
            Field::Option(id) => self.form.edit_option_text(id, text),
            Field::Args => self.form.edit_args(text),
            Field::EnvKey(index) => self.form.edit_env_key(*index, text),
            Field::EnvValue(index) => self.form.edit_env_value(*index, text),
            Field::TargetQuery => self.form.edit_target_query(text),
        }
        if let Some(list) = ListField::of(&field.control()) {
            self.form.list_edited(list);
        }
    }

    /// Folds in a daemon reply from `host`; returns what to send the form's
    /// host in answer. A repo or workspace list goes through
    /// [`Self::registry_changed`] instead.
    pub(crate) fn on_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cache: &mut BranchCache,
    ) -> Vec<ClientMessage> {
        // The form asks without a request id, so a reply carrying one
        // answers someone else.
        if let DaemonMessage::BranchNameSuggestion {
            target,
            name,
            request_id: None,
        } = msg
            && let Some(target) = Target::from_suggest(host, target)
        {
            cache.insert(target.clone(), name.clone());
            self.form.on_suggestion(&target, name);
        }
        let messages = self.form.on_message(host, msg).unwrap_or_default();
        self.replies.on_message(host, msg);
        messages
    }

    /// `inputs`' host changed its repos or workspaces: the requests the form
    /// needs, or `None` when nothing is left to spawn into and the page
    /// closes.
    pub(crate) fn registry_changed(
        &mut self,
        inputs: HostInputs,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Option<Vec<ClientMessage>> {
        self.form.set_registry(inputs, cache, now)
    }

    /// Marks `host` offline or back online; returns whether that changed.
    pub(crate) fn set_offline(&mut self, host: &HostKey, offline: bool) -> bool {
        self.form.set_offline(host, offline)
    }

    /// The spawn went to `host` under `request_id`: its reply is awaited and
    /// the last refusal is cleared.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    pub(crate) fn sent(&mut self, host: &HostKey, request_id: String) {
        self.replies.register(host, &request_id);
        self.error = None;
        self.out = Some((host.clone(), request_id));
    }

    /// Whether a spawn is out, waiting for its reply.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    pub(crate) fn spawning(&self) -> bool {
        self.out.is_some()
    }

    /// The reply to the spawn out, once it came. A refusal keeps its text
    /// as the page's error and lets the form be submitted again.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    pub(crate) fn take_reply(&mut self) -> Option<SpawnReply> {
        let (_, request_id) = self.out.as_ref()?;
        let reply = self
            .replies
            .drain()
            .into_iter()
            .find(|(came, _)| came == request_id)
            .map(|(_, reply)| reply)?;
        self.out = None;
        if let SpawnReply::Refused(text) = &reply {
            self.error = Some(text.clone());
            self.form.reopen_submit();
        }
        Some(reply)
    }

    /// The request id of the spawn out, while one is out.
    pub(crate) fn out_request(&self) -> Option<&str> {
        self.out.as_ref().map(|(_, request_id)| request_id.as_str())
    }

    /// The host the spawn out went to, while one is out.
    pub(crate) fn out_host(&self) -> Option<&HostKey> {
        self.out.as_ref().map(|(host, _)| host)
    }

    /// The spawn could not go out: `host_name` is offline. The form can be
    /// submitted again and says why.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    pub(crate) fn send_failed(&mut self, host_name: &str) {
        self.form.reopen_submit();
        self.error = Some(format!(
            "{host_name} is offline. Spawn again once it reconnects."
        ));
    }

    /// The user cancelled the checkout prompt of the spawn out, so no reply
    /// follows: the spawn is forgotten and the form, as filled, can be
    /// submitted again.
    pub(crate) fn checkout_cancelled(&mut self) {
        if let Some((_, request_id)) = self.out.take() {
            self.replies.forget(&request_id);
        }
        self.form.reopen_submit();
        self.error = None;
    }

    /// `host`'s connection closed: a spawn out to it will get no reply, and
    /// [`Self::dropped`] reports it once.
    pub(crate) fn forget_host(&mut self, host: &HostKey) {
        self.replies.drop_host(host);
    }

    /// Whether the host the spawn went to closed or started over before it
    /// answered, said once; the spawn is then no longer out, the form can
    /// be submitted again and the error line says what happened.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    pub(crate) fn dropped(&mut self) -> bool {
        let Some((host, _)) = &self.out else {
            return false;
        };
        if !self.replies.dropped(host) {
            return false;
        }
        self.out = None;
        self.form.reopen_submit();
        self.error = Some(HOST_DROPPED_LINE.to_owned());
        true
    }

    /// The text of the last refusal, until the next spawn goes out.
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

/// The reply to a spawn the phone sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SpawnReply {
    /// The new session's `SessionUpdated` echoed the request id.
    Landed { session_id: String },
    /// An `Error` or `ActionFailed` carried it, with what it said.
    Refused(String),
}

/// The replies to the spawns the phone has out, by request id: only a reply
/// from the host an id went to counts, and a host's `Welcome` forgets its
/// ids and marks it dropped until asked.
#[derive(Debug, Default)]
pub(crate) struct SpawnReplies {
    out: HashMap<String, HostKey>,
    came: Vec<(String, SpawnReply)>,
    dropped: Vec<HostKey>,
}

impl SpawnReplies {
    /// The phone sent `host` a spawn carrying `request_id`.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    pub(crate) fn register(&mut self, host: &HostKey, request_id: &str) {
        self.out.insert(request_id.to_owned(), host.clone());
    }

    /// Forgets every id out to `host`; returns whether there was one.
    pub(crate) fn forget_host(&mut self, host: &HostKey) -> bool {
        let before = self.out.len();
        self.out.retain(|_, out_host| out_host != host);
        self.out.len() != before
    }

    /// Forgets `request_id`, whose reply will never come.
    pub(crate) fn forget(&mut self, request_id: &str) {
        self.out.remove(request_id);
    }

    /// Forgets every id out to `host` and, when there was one, marks the
    /// host dropped until [`Self::dropped`] asks.
    pub(crate) fn drop_host(&mut self, host: &HostKey) {
        if self.forget_host(host) && !self.dropped.contains(host) {
            self.dropped.push(host.clone());
        }
    }

    /// Whether `request_id` is still waiting for its reply.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    pub(crate) fn is_out(&self, request_id: &str) -> bool {
        self.out.contains_key(request_id)
    }

    /// Whether `host` started over with an id out to it since last asked.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    pub(crate) fn dropped(&mut self, host: &HostKey) -> bool {
        let before = self.dropped.len();
        self.dropped.retain(|dropped| dropped != host);
        self.dropped.len() != before
    }

    /// Folds `msg` from `host`; returns whether it recorded a reply.
    pub(crate) fn on_message(&mut self, host: &HostKey, msg: &DaemonMessage) -> bool {
        match msg {
            DaemonMessage::Welcome { .. } => {
                self.drop_host(host);
                false
            }
            DaemonMessage::SessionUpdated {
                session,
                request_id: Some(id),
            } => {
                let session_id = session.id.clone();
                self.record(host, id, SpawnReply::Landed { session_id })
            }
            DaemonMessage::Error {
                message,
                request_id: Some(id),
                ..
            } => self.record(host, id, SpawnReply::Refused(message.clone())),
            DaemonMessage::ActionFailed {
                title,
                detail,
                request_id: Some(id),
                ..
            } => {
                let text = if detail.is_empty() { title } else { detail };
                self.record(host, id, SpawnReply::Refused(text.clone()))
            }
            _ => false,
        }
    }

    /// Records `reply` when `request_id` is out to `host`.
    fn record(&mut self, host: &HostKey, request_id: &str, reply: SpawnReply) -> bool {
        if self.out.get(request_id) != Some(host) {
            return false;
        }
        self.out.remove(request_id);
        self.came.push((request_id.to_owned(), reply));
        true
    }

    /// The replies that came since the last drain, oldest first.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the page's Spawn button sends through it once its submit lands"
        )
    )]
    pub(crate) fn drain(&mut self) -> Vec<(String, SpawnReply)> {
        std::mem::take(&mut self.came)
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, clippy::panic, reason = "test fixtures")]
mod tests {
    use super::*;
    use crate::spawn_form::{TabChoices, WorktreeMode};
    use crate::target::Target as HostTarget;
    use protocol::{RepoEntry, RootWorktreeStatus, SessionSnapshot, SpawnTarget, WorktreeInfo};
    use serde_json::json;
    use std::collections::BTreeMap;

    fn remote() -> HostKey {
        HostKey::of(&HostTarget::tailnet("box.tail1234.ts.net", Some(8787)))
    }

    fn other_host() -> HostKey {
        HostKey::of(&HostTarget::tailnet("den.tail1234.ts.net", Some(8787)))
    }

    fn repo(id: &str) -> RepoEntry {
        serde_json::from_value(json!({ "id": id, "name": id, "path": format!("C:/{id}") }))
            .expect("repo fixture")
    }

    /// `host` holding `repos`, online, with every agent.
    fn inputs(host: HostKey, repos: Vec<RepoEntry>) -> HostInputs {
        HostInputs {
            host,
            label: "box".to_owned(),
            repos,
            workspaces: Vec::new(),
            agents: agent_registry::descriptors(),
            agent_settings: BTreeMap::new(),
            offline: false,
            extra_args: true,
        }
    }

    fn open_over(hosts: Vec<HostInputs>) -> Option<PhoneSpawn> {
        PhoneSpawn::open(
            FormInputs {
                hosts,
                focused: None,
                tabs: TabChoices::default(),
                lock: None,
                preselected: None,
            },
            &mut BranchCache::default(),
            Instant::now(),
        )
        .map(|(spawn, _)| spawn)
    }

    /// The form on the remote host's repo `r1`.
    fn open() -> PhoneSpawn {
        open_over(vec![inputs(remote(), vec![repo("r1")])]).expect("a repo to spawn into")
    }

    fn press(spawn: &mut PhoneSpawn, control: &Control) -> Step {
        spawn.press(control, &mut BranchCache::default(), Instant::now())
    }

    fn sent(step: Step) -> Submission {
        match step {
            Step::Send(submission) => *submission,
            other => panic!("expected a spawn, got {other:?}"),
        }
    }

    fn updated(request_id: Option<&str>) -> DaemonMessage {
        let session: SessionSnapshot = serde_json::from_value(json!({
            "id": "new",
            "label": "new",
            "kind": "single",
            "members": [],
            "status": "working",
            "mode": "interactive",
            "started_at": "2026-01-01T00:00:00Z",
            "exit_code": null,
            "metrics": {
                "input_tokens": 0,
                "output_tokens": 0,
                "cost_usd": 0.0,
                "last_activity_at": null,
            },
            "recent_actions": [],
            "agent": "claude",
        }))
        .expect("session fixture");
        DaemonMessage::SessionUpdated {
            session,
            request_id: request_id.map(str::to_owned),
        }
    }

    fn welcome() -> DaemonMessage {
        DaemonMessage::Welcome {
            protocol_version: 1,
            supported_versions: vec![1],
            features: Vec::new(),
            daemon_id: None,
            origin: None,
            build_version: None,
        }
    }

    fn take(spawn: &mut PhoneSpawn, msg: &DaemonMessage) {
        spawn.on_message(&remote(), msg, &mut BranchCache::default());
    }

    #[test]
    fn open_offers_no_local_host() {
        let spawn = open();
        assert_eq!(
            spawn.host(),
            &remote(),
            "the remote host's repo is the target"
        );
        assert_eq!(spawn.page(), SpawnPage::Form);
    }

    #[test]
    fn open_is_none_with_no_repos() {
        assert!(open_over(vec![inputs(remote(), Vec::new())]).is_none());
    }

    #[test]
    fn edit_branch_reaches_the_request() {
        let mut spawn = open();
        spawn.edit(&Field::Branch, "feat", &mut BranchCache::default());

        let submission = sent(press(&mut spawn, &Control::Submit));
        assert!(
            matches!(&submission.request.target, SpawnTarget::Single { branch_name, .. } if branch_name == "feat"),
            "{:?}",
            submission.request.target
        );
    }

    #[test]
    fn landed_reply_carries_the_session_id() {
        let mut spawn = open();
        spawn.sent(&remote(), "q1".to_owned());
        assert!(spawn.spawning());
        assert_eq!(spawn.take_reply(), None, "nothing came yet");

        take(&mut spawn, &updated(Some("q1")));

        assert_eq!(
            spawn.take_reply(),
            Some(SpawnReply::Landed {
                session_id: "new".to_owned()
            })
        );
        assert!(!spawn.spawning(), "the spawn is no longer out");
    }

    #[test]
    fn an_echo_from_another_host_is_ignored() {
        let mut replies = SpawnReplies::default();
        replies.register(&remote(), "q1");

        assert!(!replies.on_message(&other_host(), &updated(Some("q1"))));
        assert!(!replies.on_message(&remote(), &updated(None)));
        assert!(!replies.on_message(&remote(), &updated(Some("other"))));
        assert_eq!(replies.drain(), Vec::new());
        assert!(replies.is_out("q1"));
    }

    #[test]
    fn error_and_action_failed_refuse_with_their_text() {
        let refusals = [
            (
                DaemonMessage::Error {
                    message: "refused".to_owned(),
                    request_id: Some("q1".to_owned()),
                    code: None,
                },
                "refused",
            ),
            (
                DaemonMessage::ActionFailed {
                    title: "Spawn failed".to_owned(),
                    detail: String::new(),
                    hint: None,
                    request_id: Some("q1".to_owned()),
                },
                "Spawn failed",
            ),
            (
                DaemonMessage::ActionFailed {
                    title: "Spawn failed".to_owned(),
                    detail: "The worktree is in use".to_owned(),
                    hint: None,
                    request_id: Some("q1".to_owned()),
                },
                "The worktree is in use",
            ),
        ];
        for (refusal, text) in refusals {
            let mut spawn = open();
            spawn.edit(&Field::Branch, "feat", &mut BranchCache::default());
            sent(press(&mut spawn, &Control::Submit));
            spawn.sent(&remote(), "q1".to_owned());

            take(&mut spawn, &refusal);

            assert_eq!(
                spawn.take_reply(),
                Some(SpawnReply::Refused(text.to_owned()))
            );
            assert_eq!(spawn.error(), Some(text));
            sent(press(&mut spawn, &Control::Submit));
        }
    }

    #[test]
    fn welcome_forgets_the_request_and_reports_dropped() {
        let mut spawn = open();
        spawn.sent(&remote(), "q1".to_owned());
        spawn.on_message(&other_host(), &welcome(), &mut BranchCache::default());
        assert!(!spawn.dropped(), "another host started over");

        take(&mut spawn, &welcome());

        assert!(spawn.dropped());
        assert!(!spawn.spawning());
        assert!(!spawn.dropped(), "said once");
        take(&mut spawn, &updated(Some("q1")));
        assert_eq!(
            spawn.take_reply(),
            None,
            "a forgotten id's echo is not the reply"
        );
    }

    /// The form on `r1` with branch `feat`, submitted once.
    fn submitted() -> PhoneSpawn {
        let mut spawn = open();
        spawn.edit(&Field::Branch, "feat", &mut BranchCache::default());
        sent(press(&mut spawn, &Control::Submit));
        spawn
    }

    #[test]
    fn a_spawn_to_an_offline_host_can_be_sent_again() {
        let mut spawn = submitted();

        spawn.send_failed("box");

        assert_eq!(
            spawn.error(),
            Some("box is offline. Spawn again once it reconnects.")
        );
        assert!(!spawn.spawning());
        sent(press(&mut spawn, &Control::Submit));
    }

    #[test]
    fn a_cancelled_checkout_forgets_the_spawn() {
        let mut spawn = submitted();
        spawn.sent(&remote(), "q1".to_owned());

        spawn.checkout_cancelled();

        assert!(!spawn.spawning());
        assert_eq!(spawn.error(), None);
        take(&mut spawn, &updated(Some("q1")));
        assert_eq!(spawn.take_reply(), None, "no reply is awaited");
        sent(press(&mut spawn, &Control::Submit));
    }

    #[test]
    fn a_closed_host_drops_its_spawn_once() {
        let mut spawn = submitted();
        spawn.sent(&remote(), "q1".to_owned());

        spawn.forget_host(&other_host());
        assert!(!spawn.dropped(), "another host closed");
        assert!(spawn.spawning());

        spawn.forget_host(&remote());
        assert!(spawn.dropped());
        assert!(!spawn.dropped(), "said once");
        assert!(!spawn.spawning());
        assert_eq!(spawn.error(), Some(HOST_DROPPED_LINE));
        sent(press(&mut spawn, &Control::Submit));
    }

    #[test]
    fn only_a_spawn_echo_with_an_id_is_read() {
        assert!(spawn_reads(&updated(Some("q1"))));
        assert!(
            !spawn_reads(&updated(None)),
            "a plain session update is not the form's"
        );
        assert!(spawn_reads(&welcome()));
    }

    #[test]
    fn back_pops_pickers_then_closes() {
        let mut spawn = open();
        spawn.push(SpawnPage::Target);
        spawn.push(SpawnPage::Branch);
        assert_eq!(spawn.page(), SpawnPage::Branch);

        assert_eq!(spawn.back(), BackStep::Pop);
        assert_eq!(spawn.page(), SpawnPage::Target);
        assert_eq!(spawn.back(), BackStep::Pop);
        assert_eq!(spawn.page(), SpawnPage::Form);
        assert_eq!(spawn.back(), BackStep::Close);
    }

    #[test]
    fn share_confirm_cancel_returns_to_the_form_and_launch_sends() {
        let mut spawn = open();
        press(&mut spawn, &Control::Mode(WorktreeMode::Existing));
        take(
            &mut spawn,
            &DaemonMessage::Worktrees {
                repo_id: "r1".to_owned(),
                worktrees: vec![WorktreeInfo {
                    branch: "feat".to_owned(),
                    path: "C:/wt/x".to_owned(),
                    status: RootWorktreeStatus::Active,
                    group_path: None,
                    size_bytes: None,
                    last_modified_unix: None,
                }],
            },
        );
        press(&mut spawn, &Control::Existing("C:/wt/x".to_owned()));
        let mut cache = BranchCache::default();

        assert!(matches!(
            press(&mut spawn, &Control::Submit),
            Step::ConfirmShare
        ));
        assert!(matches!(
            spawn.answer_share(ShareButton::Cancel, &mut cache),
            Step::Stay(messages) if messages.is_empty()
        ));
        assert!(matches!(
            press(&mut spawn, &Control::Submit),
            Step::ConfirmShare
        ));
        let launched = sent(spawn.answer_share(ShareButton::Launch, &mut cache));
        assert!(matches!(
            launched.request.target,
            SpawnTarget::Single {
                existing_worktree: Some(_),
                ..
            }
        ));
    }
}
