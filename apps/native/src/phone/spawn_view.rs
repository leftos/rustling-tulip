//! The phone's spawn page: the replies the root view kept for the spawn
//! form, fed to it, and what the form asks in answer, sent to its host.

use gpui::Context;
use protocol::{ClientMessage, DaemonMessage};

use super::PhoneRoot;
use super::hosts_view;
use super::spawn::PhoneSpawn;
use crate::RootView;
use crate::spawn_form::{FormInputs, TabChoices};
use crate::target::HostKey;

impl PhoneRoot {
    /// Opens the spawn form over the hosts the window offers a spawn and
    /// starts taking its replies; returns whether it opened, which it does
    /// not while no host offers a repo or workspace.
    pub fn open_spawn(&mut self, cx: &mut Context<Self>) -> bool {
        let slot = &mut self.spawn;
        self.root.update(cx, |root, _| {
            let inputs = FormInputs {
                hosts: root.spawn_hosts(),
                focused: None,
                tabs: TabChoices::default(),
                lock: None,
                preselected: None,
            };
            let now = (root.now)();
            let Some((spawn, messages)) = PhoneSpawn::open(inputs, &mut root.branch_cache, now)
            else {
                return false;
            };
            send_all(root, spawn.host(), messages);
            root.set_phone_spawn_listening(true);
            *slot = Some(spawn);
            true
        })
    }

    /// The current branch the open spawn form's target reported, if any.
    #[must_use]
    pub fn spawn_current_branch(&self) -> Option<String> {
        let spawn = self.spawn.as_ref()?;
        spawn.form().current_branch().map(str::to_owned)
    }

    /// Feeds the open spawn form the replies the root view kept for it,
    /// sends what they ask for to the form's host, and marks each host the
    /// form lists offline or back online. Nothing while no form is open.
    pub(super) fn take_spawn_messages(&mut self, cx: &mut Context<Self>) {
        if self.spawn.is_none() {
            return;
        }
        let messages = self
            .root
            .update(cx, |root, _| root.take_phone_spawn_messages());
        for (host, msg) in messages {
            if matches!(
                msg,
                DaemonMessage::Repos { .. } | DaemonMessage::Workspaces { .. }
            ) {
                self.apply_registry(&host, cx);
            } else {
                self.spawn_message(&host, &msg, cx);
            }
        }
        self.forget_closed_spawn_host(cx);
        self.sync_spawn_offline(cx);
    }

    /// A spawn out to a host whose connection is no longer open gets no
    /// reply: the form forgets it, as the resumes out are forgotten.
    fn forget_closed_spawn_host(&mut self, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        let root = self.root.read(cx);
        let closed = spawn
            .out_host()
            .filter(|host| !hosts_view::host_open(root, host))
            .cloned();
        if let Some(host) = closed {
            spawn.forget_host(&host);
        }
    }

    /// `host`'s repos or workspaces changed: the form takes its new
    /// registry, or the page closes when nothing is left to spawn into.
    fn apply_registry(&mut self, host: &HostKey, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        let open = self.root.update(cx, |root, _| {
            let inputs = root.spawn_host_inputs(host);
            let now = (root.now)();
            let Some(messages) = spawn.registry_changed(inputs, &mut root.branch_cache, now) else {
                root.set_phone_spawn_listening(false);
                return false;
            };
            send_all(root, spawn.host(), messages);
            true
        });
        if !open {
            self.spawn = None;
        }
    }

    /// Folds one kept reply from `host` into the form.
    fn spawn_message(&mut self, host: &HostKey, msg: &DaemonMessage, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        self.root.update(cx, |root, _| {
            let messages = spawn.on_message(host, msg, &mut root.branch_cache);
            send_all(root, spawn.host(), messages);
        });
    }

    /// Marks each host the window offers a spawn offline or back online in
    /// the form.
    fn sync_spawn_offline(&mut self, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        let root = self.root.read(cx);
        for host in root.spawn_host_keys() {
            spawn.set_offline(&host, root.is_remote_offline(&host));
        }
    }
}

/// Sends each of `messages` to `host`, in order.
fn send_all(root: &RootView, host: &HostKey, messages: Vec<ClientMessage>) {
    for msg in messages {
        root.send_to(host, msg);
    }
}
