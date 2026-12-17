//! The remote hosts' updates this client asked for: one pending update per
//! host, from the request through the host's answer, its daemon's restart
//! and its next `Welcome`, to the toast that says how it went. Plain state
//! and the toasts to show; the view sends, draws and ticks
//! (`docs/plans/remote-update.md`, "Client to host, in the client").

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::connection_picker::version_against;
use crate::notices::{ToastKind, ToastSpec};
use crate::target::HostKey;

/// How long a host has to answer a request, `RemoteUpdateStarted` or a
/// refusal, before the client says it has not come back. The host answers
/// only after it downloads and checks the release, counts down 10 s and
/// waits up to 30 s for its own app, so the bound is generous.
pub const ASK_BOUND: Duration = Duration::from_mins(5);

/// How long a host that started its update has to come back with a
/// `Welcome` after its connection dropped, or after it started when no drop
/// is seen. The installer and the daemon's restart take seconds, and the
/// client redials every 10 s at most.
pub const RETURN_BOUND: Duration = Duration::from_secs(120);

/// Where a pending update stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// The request is sent; the host has not answered.
    Asking,
    /// The host's connection dropped while the request was unanswered.
    AskingDropped,
    /// The host launched the update to `version`.
    Started { version: String },
    /// The host's connection dropped after it started the update.
    Dropped { version: String },
    /// The host came back still on `build_version`; its update result may
    /// follow.
    BackOld {
        version: String,
        build_version: String,
    },
    /// The host came back still on `build_version` with its request
    /// unanswered; an update result may follow.
    BackUnanswered { build_version: String },
}

/// One host's update in flight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// The id the request went with, which the host's answer echoes.
    pub request_id: String,
    /// The host's name as its Connections row shows it.
    pub name: String,
    /// The host's build version when the request went out, as its
    /// connection last reported it.
    pub asked_on: Option<String>,
    /// The host's build version when it was back unanswered and the request
    /// was sent again; a busy refusal then goes back to waiting for the
    /// first update.
    pub back_on: Option<String>,
    pub phase: Phase,
    /// When the update ends unanswered.
    pub deadline: Instant,
    /// Whether this app updates itself once the host runs the new release:
    /// recorded when the update was confirmed, for a release that breaks
    /// sessions or the protocol and is newer than this app.
    pub self_update_after: bool,
    /// Whether the host back on the new release may refuse this app's
    /// `Hello` for sharing no protocol version, which then counts as the
    /// update done: recorded when the update was confirmed, for a release
    /// that breaks the protocol.
    pub expects_refusal: bool,
}

/// The host an update request goes to, as the requester knows it.
#[derive(Debug, Clone, Copy)]
pub struct AskedHost<'a> {
    /// The host's name as its Connections row shows it.
    pub name: &'a str,
    /// The host's build version, as its connection's `Welcome` last
    /// reported it.
    pub build_version: Option<&'a str>,
}

/// What a confirmed update expects once its host runs the new release.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AfterUpdate {
    /// This app updates itself after the host ([`Pending::self_update_after`]).
    pub self_update_after: bool,
    /// The host may refuse this app's `Hello` for sharing no protocol
    /// version ([`Pending::expects_refusal`]).
    pub expects_refusal: bool,
}

/// Every host's pending update, by host.
#[derive(Debug, Default)]
pub struct RemoteUpdates {
    pending: HashMap<HostKey, Pending>,
    /// The host and request id of a flagged update whose host now runs the
    /// new release: this app's own update is owed.
    self_update: Option<(HostKey, String)>,
}

/// What the key of every host's update toast starts with.
pub const TOAST_PREFIX: &str = "remote-update-";

/// The key of `host`'s update toast, which every step updates in place.
#[must_use]
pub fn toast_key(host: &HostKey) -> String {
    format!("{TOAST_PREFIX}{}", host.wire().unwrap_or("this-pc"))
}

/// The toast of `host`'s update: an Error toast stays until its × closes
/// it or a later step replaces it; the others go by themselves.
fn toast(host: &HostKey, kind: ToastKind, title: String, detail: Option<String>) -> ToastSpec {
    ToastSpec {
        kind,
        title,
        detail,
        key: Some(toast_key(host)),
        sticky: kind == ToastKind::Error,
        actions: Vec::new(),
    }
}

/// The sticky progress toast of `host`'s update.
fn progress(host: &HostKey, title: String) -> ToastSpec {
    ToastSpec {
        sticky: true,
        ..toast(host, ToastKind::Info, title, None)
    }
}

/// Whether a host back on `build_version` runs the update to `version`, or
/// a newer release.
fn reached(build_version: &str, version: &str) -> bool {
    build_version == version
        || version_against(Some(build_version), version).is_some_and(|(_, behind)| !behind)
}

/// Whether `build_version` is newer than the version the request saw at
/// `asked_on`: false when either is unknown or does not parse.
fn is_newer(asked_on: Option<&str>, build_version: &str) -> bool {
    version_against(asked_on, build_version).is_some_and(|(_, newer)| newer)
}

impl RemoteUpdates {
    /// The request `request_id` went to `host`, as `asked` names it: its
    /// update is pending, and the Asking toast shows. A request sent while
    /// the host was back unanswered replaces that update, keeping its
    /// `asked_on` and either request's flags and remembering the host's
    /// build version in `back_on`. `after` says whether this app's own
    /// update is owed once the host runs the new release, and whether a
    /// refusal for sharing no protocol version means it does.
    pub fn request(
        &mut self,
        host: &HostKey,
        asked: AskedHost<'_>,
        request_id: String,
        after: AfterUpdate,
        now: Instant,
    ) -> ToastSpec {
        let AskedHost {
            name,
            build_version,
        } = asked;
        let previous = self.pending.remove(host);
        let (asked_on, back_on, self_update_after, expects_refusal) = match previous {
            Some(Pending {
                asked_on,
                phase:
                    Phase::BackUnanswered {
                        build_version: back_version,
                    },
                self_update_after,
                expects_refusal,
                ..
            }) => (
                asked_on,
                Some(back_version),
                self_update_after || after.self_update_after,
                expects_refusal || after.expects_refusal,
            ),
            _ => (
                build_version.map(str::to_owned),
                None,
                after.self_update_after,
                after.expects_refusal,
            ),
        };
        self.pending.insert(
            host.clone(),
            Pending {
                request_id,
                name: name.to_owned(),
                asked_on,
                back_on,
                phase: Phase::Asking,
                deadline: now + ASK_BOUND,
                self_update_after,
                expects_refusal,
            },
        );
        progress(host, format!("Asking {name} to update…"))
    }

    /// `host` answered `request_id`: it is updating to `version`. An answer
    /// that arrives after a drop, or after the host came back unanswered,
    /// still counts.
    pub fn on_started(
        &mut self,
        host: &HostKey,
        request_id: &str,
        version: &str,
        now: Instant,
    ) -> Option<ToastSpec> {
        let pending = self.pending.get_mut(host)?;
        let awaiting = matches!(
            &pending.phase,
            Phase::Asking | Phase::AskingDropped | Phase::BackUnanswered { .. }
        );
        if pending.request_id != request_id || !awaiting {
            return None;
        }
        pending.phase = Phase::Started {
            version: version.to_owned(),
        };
        pending.deadline = now + RETURN_BOUND;
        Some(progress(
            host,
            format!("{} is updating to {version}…", pending.name),
        ))
    }

    /// `host` refused `request_id`, or cancelled it, saying `message` with
    /// `code`. A busy refusal for a request sent again after the host came
    /// back unanswered means the first update is still at work, so the
    /// update goes back to waiting for it; any other refusal ends this
    /// client's pending update with the refusal toast.
    pub fn on_refused(
        &mut self,
        host: &HostKey,
        request_id: &str,
        message: &str,
        code: Option<&str>,
    ) -> Option<ToastSpec> {
        let pending = self.pending.get(host)?;
        if pending.request_id != request_id {
            return None;
        }
        if code == Some(protocol::error_codes::BUSY)
            && let Some(back_version) = &pending.back_on
        {
            let name = pending.name.clone();
            let build_version = back_version.clone();
            let pending = self.pending.get_mut(host)?;
            pending.phase = Phase::BackUnanswered { build_version };
            return Some(toast(
                host,
                ToastKind::Info,
                format!("{name} is already updating"),
                None,
            ));
        }
        let pending = self.pending.remove(host)?;
        Some(toast(
            host,
            ToastKind::Error,
            format!("{} didn't update", pending.name),
            Some(message.to_owned()),
        ))
    }

    /// `host`'s connection is not open: a started update waits
    /// [`RETURN_BOUND`] from the first drop for the host's `Welcome`; an
    /// unanswered request, still asking or back unanswered, records the drop
    /// and keeps its bound; a host back on its old release keeps its phase
    /// and bound.
    pub fn on_drop(&mut self, host: &HostKey, now: Instant) {
        let Some(pending) = self.pending.get_mut(host) else {
            return;
        };
        match &pending.phase {
            Phase::Started { version } => {
                pending.phase = Phase::Dropped {
                    version: version.clone(),
                };
                pending.deadline = now + RETURN_BOUND;
            }
            Phase::Asking | Phase::BackUnanswered { .. } => {
                pending.phase = Phase::AskingDropped;
            }
            Phase::BackOld { .. } | Phase::AskingDropped | Phase::Dropped { .. } => {}
        }
    }

    /// `host` said `Welcome` reporting `build_version`: after it started
    /// its update, it either runs the new release, which ends the update,
    /// or still the old one, whose result may follow; back on its old
    /// release, a build version reaching the update's version ends it as
    /// updated; after a drop while asking, it ends as updated when the
    /// reported version is newer than the one the request saw, else the host
    /// is back unanswered; a host back unanswered that reports a newer
    /// version ends as updated. A host that reports no version is left to
    /// its bound.
    pub fn on_welcome(&mut self, host: &HostKey, build_version: Option<&str>) -> Option<ToastSpec> {
        let build_version = build_version?;
        let phase = self.pending.get(host)?.phase.clone();
        match phase {
            Phase::Started { version } | Phase::Dropped { version } => {
                self.welcome_after_started(host, &version, build_version)
            }
            Phase::BackOld { version, .. } => self.welcome_while_old(host, &version, build_version),
            Phase::AskingDropped => self.welcome_after_drop(host, build_version),
            Phase::BackUnanswered { .. } => self.welcome_after_unanswered(host, build_version),
            Phase::Asking => None,
        }
    }

    /// `host` welcomed on `build_version` after its update to `version`
    /// started: it ends as updated if it runs `version` or a newer release,
    /// else it is back on its old release, whose result may follow.
    fn welcome_after_started(
        &mut self,
        host: &HostKey,
        version: &str,
        build_version: &str,
    ) -> Option<ToastSpec> {
        if reached(build_version, version) {
            let pending = self.pending.remove(host)?;
            return Some(self.updated(host, &pending, version));
        }
        let pending = self.pending.get_mut(host)?;
        let name = pending.name.clone();
        pending.phase = Phase::BackOld {
            version: version.to_owned(),
            build_version: build_version.to_owned(),
        };
        Some(toast(
            host,
            ToastKind::Error,
            old_title(&name, build_version),
            None,
        ))
    }

    /// `host` welcomed on `build_version` after dropping while its request
    /// was unanswered: a newer release than the one it was asked on ends the
    /// update as updated, else it is back unanswered on `build_version`.
    fn welcome_after_drop(&mut self, host: &HostKey, build_version: &str) -> Option<ToastSpec> {
        let newer = self
            .pending
            .get(host)
            .is_some_and(|pending| is_newer(pending.asked_on.as_deref(), build_version));
        if newer {
            let pending = self.pending.remove(host)?;
            return Some(self.updated(host, &pending, build_version));
        }
        let pending = self.pending.get_mut(host)?;
        let name = pending.name.clone();
        pending.phase = Phase::BackUnanswered {
            build_version: build_version.to_owned(),
        };
        Some(toast(
            host,
            ToastKind::Info,
            format!("{name} is back, still on {build_version}"),
            None,
        ))
    }

    /// `host` welcomed back unanswered on `build_version`: a newer release
    /// than the one it was asked on ends the update as updated; anything
    /// else changes nothing.
    fn welcome_after_unanswered(
        &mut self,
        host: &HostKey,
        build_version: &str,
    ) -> Option<ToastSpec> {
        let pending = self.pending.get(host)?;
        if !is_newer(pending.asked_on.as_deref(), build_version) {
            return None;
        }
        let pending = self.pending.remove(host)?;
        Some(self.updated(host, &pending, build_version))
    }

    /// `host` welcomed on `build_version` while back on its old release
    /// after an update to `version` started: a build version reaching
    /// `version` ends the update as updated, replacing the error toast;
    /// anything else changes nothing.
    fn welcome_while_old(
        &mut self,
        host: &HostKey,
        version: &str,
        build_version: &str,
    ) -> Option<ToastSpec> {
        if !reached(build_version, version) {
            return None;
        }
        let pending = self.pending.remove(host)?;
        Some(self.updated(host, &pending, version))
    }

    /// `host` refused this client's `Hello` saying `reason`: an update that
    /// expected it, after it started or went unanswered, and a refusal for
    /// sharing no protocol version means the host runs a newer release,
    /// which ends the update and owes this app's own update when it was
    /// flagged. Anything else changes nothing.
    pub fn on_auth_failed(&mut self, host: &HostKey, reason: &str) -> Option<ToastSpec> {
        let pending = self.pending.get(host)?;
        let version = match &pending.phase {
            Phase::Started { version } | Phase::Dropped { version } => Some(version.clone()),
            Phase::AskingDropped | Phase::BackUnanswered { .. } => None,
            Phase::Asking | Phase::BackOld { .. } => return None,
        };
        if !pending.expects_refusal || !reason.starts_with(protocol::NO_COMMON_PROTOCOL_REASON) {
            return None;
        }
        let pending = self.pending.remove(host)?;
        Some(match version {
            Some(version) => self.updated(host, &pending, &version),
            None => self.updated_to_newer(host, &pending),
        })
    }

    /// Records this app's own update owed when `pending` was flagged.
    fn owe_self_update(&mut self, host: &HostKey, pending: &Pending) {
        if pending.self_update_after {
            self.self_update = Some((host.clone(), pending.request_id.clone()));
        }
    }

    /// `host`'s ended `pending` update reached `version`: the toast that
    /// says so, and this app's own update owed when the update was flagged.
    fn updated(&mut self, host: &HostKey, pending: &Pending, version: &str) -> ToastSpec {
        self.owe_self_update(host, pending);
        toast(
            host,
            ToastKind::Info,
            format!("{} updated to {version}", pending.name),
            None,
        )
    }

    /// `host`'s ended `pending` update reached a newer release whose version
    /// is unknown: the toast that says so, and this app's own update owed
    /// when the update was flagged.
    fn updated_to_newer(&mut self, host: &HostKey, pending: &Pending) -> ToastSpec {
        self.owe_self_update(host, pending);
        toast(
            host,
            ToastKind::Info,
            format!("{} updated to a newer release", pending.name),
            None,
        )
    }

    /// The host and request id of the flagged update whose host now runs
    /// the new release, once: this app's own update is owed.
    pub fn take_self_update(&mut self) -> Option<(HostKey, String)> {
        self.self_update.take()
    }

    /// `host` sent how its last update ended: a failure says why under
    /// the toast of a host back on its old release, back unanswered or still
    /// started on a connection that never dropped, and either ends that
    /// update. A result with no such update pending is ignored.
    pub fn on_result(&mut self, host: &HostKey, ok: bool, message: &str) -> Option<ToastSpec> {
        let pending = self.pending.get(host)?;
        let build_version = match &pending.phase {
            Phase::BackOld { build_version, .. } | Phase::BackUnanswered { build_version } => {
                Some(build_version.clone())
            }
            Phase::Started { .. } | Phase::Dropped { .. } => pending.asked_on.clone(),
            Phase::Asking | Phase::AskingDropped => return None,
        };
        let pending = self.pending.remove(host)?;
        (!ok).then(|| {
            let title = build_version.map_or_else(
                || format!("{} didn't update", pending.name),
                |version| old_title(&pending.name, &version),
            );
            toast(host, ToastKind::Error, title, Some(message.to_owned()))
        })
    }

    /// Ends every update whose bound passed by `now`: the toast for each
    /// host that has not come back; a host back on its old release or back
    /// unanswered ends silently.
    pub fn expire(&mut self, now: Instant) -> Vec<ToastSpec> {
        let due: Vec<HostKey> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.deadline <= now)
            .map(|(host, _)| host.clone())
            .collect();
        due.into_iter()
            .filter_map(|host| {
                let pending = self.pending.remove(&host)?;
                let silent = matches!(
                    &pending.phase,
                    Phase::BackOld { .. } | Phase::BackUnanswered { .. }
                );
                (!silent).then(|| {
                    toast(
                        &host,
                        ToastKind::Warning,
                        format!(
                            "{} hasn't come back; it may still be updating.",
                            pending.name
                        ),
                        None,
                    )
                })
            })
            .collect()
    }

    /// Whether `host` has an update pending: a host back unanswered is not
    /// pending, so it can be offered an update again.
    #[must_use]
    pub fn is_pending(&self, host: &HostKey) -> bool {
        self.pending
            .get(host)
            .is_some_and(|pending| !matches!(&pending.phase, Phase::BackUnanswered { .. }))
    }

    /// Whether any host has an update pending, a host back unanswered
    /// included, so the expiry tick keeps running.
    #[must_use]
    pub fn any_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// `host`'s pending update.
    #[must_use]
    pub fn pending(&self, host: &HostKey) -> Option<&Pending> {
        self.pending.get(host)
    }
}

/// The title of a host back on `build_version`.
fn old_title(name: &str, build_version: &str) -> String {
    format!("{name} didn't update; it is still on {build_version}")
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;

    const ID: &str = "req-1";

    fn host() -> HostKey {
        HostKey::Remote("box.tail1234.ts.net".to_owned())
    }

    /// Updates with `host()`'s request sent at `now`, its connection last
    /// reporting `build_version`.
    fn asked_with(now: Instant, build_version: Option<&str>) -> RemoteUpdates {
        let mut updates = RemoteUpdates::default();
        updates.request(
            &host(),
            AskedHost {
                name: "box",
                build_version,
            },
            ID.to_owned(),
            AfterUpdate::default(),
            now,
        );
        updates
    }

    /// Updates with `host()`'s request sent at `now`, its build version
    /// unknown.
    fn asked(now: Instant) -> RemoteUpdates {
        asked_with(now, None)
    }

    /// Updates whose host started its update to 0.12.0 at `now`.
    fn started(now: Instant) -> RemoteUpdates {
        let mut updates = asked(now);
        updates
            .on_started(&host(), ID, "0.12.0", now)
            .expect("the answer is ours");
        updates
    }

    /// Updates with `host()`'s flagged request sent at `now`, its connection
    /// last reporting `build_version`: this app updates itself after the
    /// host.
    fn flagged_with(now: Instant, build_version: Option<&str>) -> RemoteUpdates {
        let mut updates = RemoteUpdates::default();
        let flagged = AfterUpdate {
            self_update_after: true,
            expects_refusal: true,
        };
        updates.request(
            &host(),
            AskedHost {
                name: "box",
                build_version,
            },
            ID.to_owned(),
            flagged,
            now,
        );
        updates
    }

    /// Updates with `host()`'s flagged request sent at `now`, its build
    /// version unknown.
    fn flagged_asked(now: Instant) -> RemoteUpdates {
        flagged_with(now, None)
    }

    /// Updates whose flagged host started its update to 0.12.0 at `now`
    /// and then dropped.
    fn flagged_dropped(now: Instant) -> RemoteUpdates {
        let mut updates = flagged_asked(now);
        updates
            .on_started(&host(), ID, "0.12.0", now)
            .expect("the answer is ours");
        updates.on_drop(&host(), now);
        updates
    }

    const NO_COMMON: &str = "no compatible protocol version: client advertises scalar=30 \
                             + range=[30], daemon supports [31]";

    #[test]
    fn a_flagged_update_owes_this_apps_update_once_the_host_welcomes_on_the_new_version() {
        let now = Instant::now();
        let mut updates = flagged_dropped(now);
        assert_eq!(
            updates.take_self_update(),
            None,
            "not before the host is back"
        );
        assert!(updates.on_welcome(&host(), Some("0.12.0")).is_some());
        assert_eq!(updates.take_self_update(), Some((host(), ID.to_owned())));
        assert_eq!(updates.take_self_update(), None, "taken once");
    }

    #[test]
    fn an_unflagged_update_owes_nothing_after_the_host_welcomes() {
        let now = Instant::now();
        let mut updates = started(now);
        updates.on_drop(&host(), now);
        assert!(updates.on_welcome(&host(), Some("0.12.0")).is_some());
        assert_eq!(updates.take_self_update(), None);
    }

    #[test]
    fn no_common_protocol_after_a_flagged_drop_counts_as_updated() {
        let now = Instant::now();
        let mut updates = flagged_dropped(now);
        let spec = updates
            .on_auth_failed(&host(), NO_COMMON)
            .expect("the host runs the new release");
        assert_eq!(spec.title, "box updated to 0.12.0");
        assert_eq!(spec.kind, ToastKind::Info);
        assert!(!spec.sticky);
        assert!(!updates.is_pending(&host()));
        assert_eq!(updates.take_self_update(), Some((host(), ID.to_owned())));
    }

    #[test]
    fn no_common_protocol_after_an_unflagged_drop_changes_nothing() {
        let now = Instant::now();
        let mut updates = started(now);
        updates.on_drop(&host(), now);
        assert_eq!(updates.on_auth_failed(&host(), NO_COMMON), None);
        assert!(updates.is_pending(&host()));
        assert_eq!(updates.take_self_update(), None);
    }

    #[test]
    fn another_auth_failure_after_a_flagged_drop_changes_nothing() {
        let now = Instant::now();
        let mut updates = flagged_dropped(now);
        for reason in ["bad token", "device not approved"] {
            assert_eq!(updates.on_auth_failed(&host(), reason), None, "{reason}");
        }
        assert!(updates.is_pending(&host()));
        assert_eq!(updates.take_self_update(), None);
    }

    #[test]
    fn no_common_protocol_while_asking_changes_nothing() {
        let now = Instant::now();
        let mut updates = flagged_asked(now);
        assert_eq!(updates.on_auth_failed(&host(), NO_COMMON), None);
        assert!(updates.is_pending(&host()));
        assert_eq!(updates.take_self_update(), None);
    }

    #[test]
    fn a_flagged_update_that_fails_or_vanishes_owes_nothing() {
        let now = Instant::now();
        let mut refused = flagged_asked(now);
        assert!(refused.on_refused(&host(), ID, "no", None).is_some());
        assert_eq!(refused.take_self_update(), None, "a refusal");

        let mut old = flagged_dropped(now);
        assert!(old.on_welcome(&host(), Some("0.11.0")).is_some());
        assert!(old.on_result(&host(), false, "failed").is_some());
        assert_eq!(old.take_self_update(), None, "back on the old release");

        let mut gone = flagged_dropped(now);
        assert_eq!(gone.expire(now + RETURN_BOUND).len(), 1);
        assert_eq!(gone.take_self_update(), None, "never came back");
    }

    #[test]
    fn a_request_shows_asking() {
        let now = Instant::now();
        let mut updates = RemoteUpdates::default();
        let spec = updates.request(
            &host(),
            AskedHost {
                name: "box",
                build_version: None,
            },
            ID.to_owned(),
            AfterUpdate::default(),
            now,
        );
        assert_eq!(spec.title, "Asking box to update…");
        assert_eq!(spec.kind, ToastKind::Info);
        assert!(spec.sticky);
        assert_eq!(
            spec.key.as_deref(),
            Some("remote-update-box.tail1234.ts.net")
        );
        assert!(updates.is_pending(&host()));
    }

    #[test]
    fn started_shows_updating_to_the_version() {
        let now = Instant::now();
        let mut updates = asked(now);
        assert_eq!(updates.on_started(&host(), "other", "0.12.0", now), None);
        let spec = updates
            .on_started(&host(), ID, "0.12.0", now)
            .expect("the answer is ours");
        assert_eq!(spec.title, "box is updating to 0.12.0…");
        assert!(spec.sticky);
        assert_eq!(
            updates.pending(&host()).map(|pending| &pending.phase),
            Some(&Phase::Started {
                version: "0.12.0".to_owned()
            })
        );
    }

    #[test]
    fn a_refusal_with_our_id_is_ours_and_ends_the_update() {
        let mut updates = asked(Instant::now());
        let spec = updates
            .on_refused(
                &host(),
                ID,
                "This host is already on the newest release.",
                Some("update_refused"),
            )
            .expect("the refusal is ours");
        assert_eq!(spec.title, "box didn't update");
        assert_eq!(
            spec.detail.as_deref(),
            Some("This host is already on the newest release.")
        );
        assert_eq!(spec.kind, ToastKind::Error);
        assert!(spec.sticky);
        assert!(!updates.is_pending(&host()));
    }

    #[test]
    fn a_refusal_with_another_id_is_not_ours() {
        let mut updates = asked(Instant::now());
        assert_eq!(updates.on_refused(&host(), "other", "no", None), None);
        let elsewhere = HostKey::Remote("den.tail1234.ts.net".to_owned());
        assert_eq!(updates.on_refused(&elsewhere, ID, "no", None), None);
        assert!(updates.is_pending(&host()));
    }

    #[test]
    fn welcome_on_the_new_version_succeeds() {
        let now = Instant::now();
        let mut updates = started(now);
        updates.on_drop(&host(), now);
        let spec = updates
            .on_welcome(&host(), Some("0.12.0"))
            .expect("the host is back");
        assert_eq!(spec.title, "box updated to 0.12.0");
        assert_eq!(spec.kind, ToastKind::Info);
        assert!(!spec.sticky);
        assert!(!updates.is_pending(&host()));
        let mut newer = started(now);
        assert!(newer.on_welcome(&host(), Some("0.12.1")).is_some());
        assert!(!newer.is_pending(&host()), "a newer release counts too");
    }

    #[test]
    fn welcome_on_an_old_version_says_it_did_not_update() {
        let now = Instant::now();
        let mut updates = started(now);
        updates.on_drop(&host(), now);
        let spec = updates
            .on_welcome(&host(), Some("0.11.0"))
            .expect("the host is back");
        assert_eq!(spec.title, "box didn't update; it is still on 0.11.0");
        assert_eq!(spec.kind, ToastKind::Error);
        assert!(spec.sticky);
        assert_eq!(asked(now).on_welcome(&host(), Some("0.11.0")), None);
    }

    #[test]
    fn a_failed_result_after_an_old_welcome_adds_its_message() {
        let now = Instant::now();
        let mut updates = started(now);
        updates.on_welcome(&host(), Some("0.11.0"));
        let spec = updates
            .on_result(&host(), false, "The installer exited with code 3.")
            .expect("the result explains the old release");
        assert_eq!(spec.title, "box didn't update; it is still on 0.11.0");
        assert_eq!(
            spec.detail.as_deref(),
            Some("The installer exited with code 3.")
        );
        assert!(!updates.is_pending(&host()));
    }

    #[test]
    fn a_result_while_started_ends_the_wait() {
        let now = Instant::now();
        let mut updates = asked_with(now, Some("0.11.0"));
        updates
            .on_started(&host(), ID, "0.12.0", now)
            .expect("the answer is ours");
        let spec = updates
            .on_result(&host(), false, "The installer exited with code 4.")
            .expect("the result explains the failed update");
        assert_eq!(spec.title, "box didn't update; it is still on 0.11.0");
        assert_eq!(
            spec.detail.as_deref(),
            Some("The installer exited with code 4.")
        );
        assert_eq!(spec.kind, ToastKind::Error);
        assert!(spec.sticky);
        assert!(!updates.any_pending());
        assert_eq!(updates.expire(now + RETURN_BOUND), []);
    }

    #[test]
    fn a_result_with_no_pending_update_is_ignored() {
        let now = Instant::now();
        let mut updates = RemoteUpdates::default();
        assert_eq!(updates.on_result(&host(), false, "failed"), None);
        let mut asking = asked(now);
        assert_eq!(asking.on_result(&host(), false, "failed"), None);
        assert!(asking.is_pending(&host()), "a request still waits");
    }

    #[test]
    fn no_answer_within_the_ask_bound_expires() {
        let now = Instant::now();
        let mut updates = asked(now);
        assert_eq!(updates.expire(now + Duration::from_secs(299)), []);
        let specs = updates.expire(now + ASK_BOUND);
        assert_eq!(
            specs
                .iter()
                .map(|spec| spec.title.as_str())
                .collect::<Vec<_>>(),
            ["box hasn't come back; it may still be updating."]
        );
        assert_eq!(
            specs.first().map(|spec| spec.kind),
            Some(ToastKind::Warning)
        );
        assert!(!updates.is_pending(&host()));
    }

    #[test]
    fn no_welcome_within_the_return_bound_after_a_drop_expires() {
        let now = Instant::now();
        let mut updates = started(now);
        let dropped = now + Duration::from_secs(30);
        updates.on_drop(&host(), dropped);
        updates.on_drop(&host(), dropped + Duration::from_secs(10));
        assert_eq!(updates.expire(dropped + Duration::from_secs(119)), []);
        assert_eq!(updates.expire(dropped + RETURN_BOUND).len(), 1);
        assert!(!updates.is_pending(&host()));
    }

    #[test]
    fn a_drop_before_started_does_not_start_the_return_bound() {
        let now = Instant::now();
        let mut updates = asked(now);
        updates.on_drop(&host(), now);
        assert_eq!(updates.expire(now + RETURN_BOUND), []);
        assert_eq!(
            updates.pending(&host()).map(|pending| &pending.phase),
            Some(&Phase::AskingDropped)
        );
        assert_eq!(updates.expire(now + ASK_BOUND).len(), 1);
    }

    #[test]
    fn a_host_back_unanswered_on_its_old_release_says_so() {
        let now = Instant::now();
        let mut updates = asked_with(now, Some("0.11.0"));
        updates.on_drop(&host(), now);
        assert_eq!(
            updates.pending(&host()).map(|pending| &pending.phase),
            Some(&Phase::AskingDropped)
        );
        assert_eq!(updates.on_welcome(&host(), None), None);
        assert_eq!(
            updates.pending(&host()).map(|pending| &pending.phase),
            Some(&Phase::AskingDropped),
            "no reported version says nothing"
        );

        let spec = updates
            .on_welcome(&host(), Some("0.11.0"))
            .expect("the host is back");
        assert_eq!(spec.title, "box is back, still on 0.11.0");
        assert_eq!(spec.kind, ToastKind::Info);
        assert!(!spec.sticky);
        assert_eq!(spec.detail, None);
        assert_eq!(
            spec.key.as_deref(),
            Some("remote-update-box.tail1234.ts.net")
        );
        assert_eq!(
            updates.pending(&host()).map(|pending| &pending.phase),
            Some(&Phase::BackUnanswered {
                build_version: "0.11.0".to_owned()
            })
        );
        assert!(!updates.is_pending(&host()));
        assert!(updates.any_pending());
        assert_eq!(
            updates.on_welcome(&host(), Some("0.10.0")),
            None,
            "an older release says nothing more"
        );
        assert_eq!(updates.on_welcome(&host(), None), None);
        assert_eq!(
            updates.pending(&host()).map(|pending| &pending.phase),
            Some(&Phase::BackUnanswered {
                build_version: "0.11.0".to_owned()
            })
        );
    }

    #[test]
    fn a_host_back_on_a_newer_release_counts_as_updated() {
        let now = Instant::now();
        let mut updates = asked_with(now, Some("0.11.0"));
        updates.on_drop(&host(), now);
        let spec = updates
            .on_welcome(&host(), Some("0.12.0"))
            .expect("the host is back on the new release");
        assert_eq!(spec.title, "box updated to 0.12.0");
        assert_eq!(spec.kind, ToastKind::Info);
        assert!(!spec.sticky);
        assert!(!updates.is_pending(&host()));
        assert!(!updates.any_pending());

        let mut flagged = flagged_with(now, Some("0.11.0"));
        flagged.on_drop(&host(), now);
        let spec = flagged
            .on_welcome(&host(), Some("0.12.0"))
            .expect("the host is back on the new release");
        assert_eq!(spec.title, "box updated to 0.12.0");
        assert_eq!(flagged.take_self_update(), Some((host(), ID.to_owned())));

        let mut answered = asked_with(now, Some("0.11.0"));
        answered.on_drop(&host(), now);
        assert!(answered.on_welcome(&host(), Some("0.11.0")).is_some());
        let spec = answered
            .on_welcome(&host(), Some("0.12.0"))
            .expect("a later welcome on the new release ends it");
        assert_eq!(spec.title, "box updated to 0.12.0");
        assert!(!answered.any_pending());
    }

    #[test]
    fn a_late_start_after_a_drop_still_counts() {
        let now = Instant::now();
        let mut updates = asked_with(now, Some("0.11.0"));
        updates.on_drop(&host(), now);
        let spec = updates
            .on_started(&host(), ID, "0.12.0", now)
            .expect("a late answer is still ours");
        assert_eq!(spec.title, "box is updating to 0.12.0…");
        assert_eq!(
            updates.pending(&host()).map(|pending| &pending.phase),
            Some(&Phase::Started {
                version: "0.12.0".to_owned()
            })
        );

        let mut unanswered = asked_with(now, Some("0.11.0"));
        unanswered.on_drop(&host(), now);
        assert!(unanswered.on_welcome(&host(), Some("0.11.0")).is_some());
        let spec = unanswered
            .on_started(&host(), ID, "0.12.0", now)
            .expect("a late answer is still ours");
        assert_eq!(spec.title, "box is updating to 0.12.0…");
    }

    #[test]
    fn a_failed_result_after_an_unanswered_return_says_why() {
        let now = Instant::now();
        let mut updates = asked_with(now, Some("0.11.0"));
        updates.on_drop(&host(), now);
        assert!(updates.on_welcome(&host(), Some("0.11.0")).is_some());
        let spec = updates
            .on_result(&host(), false, "The installer exited with code 3.")
            .expect("the result explains the failure");
        assert_eq!(spec.title, "box didn't update; it is still on 0.11.0");
        assert_eq!(
            spec.detail.as_deref(),
            Some("The installer exited with code 3.")
        );
        assert_eq!(spec.kind, ToastKind::Error);
        assert!(spec.sticky);
        assert!(!updates.is_pending(&host()));
        assert!(!updates.any_pending());

        let mut succeeded = asked_with(now, Some("0.11.0"));
        succeeded.on_drop(&host(), now);
        assert!(succeeded.on_welcome(&host(), Some("0.11.0")).is_some());
        assert_eq!(succeeded.on_result(&host(), true, ""), None);
        assert!(!succeeded.any_pending(), "a success ends with no toast");

        let mut asking_dropped = asked_with(now, Some("0.11.0"));
        asking_dropped.on_drop(&host(), now);
        assert_eq!(asking_dropped.on_result(&host(), false, "failed"), None);
        assert!(asking_dropped.any_pending());
    }

    #[test]
    fn an_unanswered_return_expires_silently() {
        let now = Instant::now();
        let mut updates = asked_with(now, Some("0.11.0"));
        updates.on_drop(&host(), now);
        assert!(updates.on_welcome(&host(), Some("0.11.0")).is_some());
        assert_eq!(updates.expire(now + Duration::from_secs(299)), []);
        assert_eq!(updates.expire(now + ASK_BOUND), []);
        assert!(!updates.any_pending());
    }

    #[test]
    fn a_second_drop_keeps_the_first_bound() {
        let now = Instant::now();
        let mut updates = asked_with(now, Some("0.11.0"));
        updates.on_drop(&host(), now + Duration::from_secs(10));
        updates.on_drop(&host(), now + Duration::from_secs(20));
        assert_eq!(
            updates.pending(&host()).map(|pending| &pending.phase),
            Some(&Phase::AskingDropped)
        );
        assert_eq!(updates.expire(now + Duration::from_secs(299)), []);
        let specs = updates.expire(now + ASK_BOUND);
        assert_eq!(specs.len(), 1);
        assert_eq!(
            specs[0].title,
            "box hasn't come back; it may still be updating."
        );
        assert_eq!(specs[0].kind, ToastKind::Warning);

        let mut unanswered = asked_with(now, Some("0.11.0"));
        unanswered.on_drop(&host(), now + Duration::from_secs(10));
        assert!(unanswered.on_welcome(&host(), Some("0.11.0")).is_some());
        unanswered.on_drop(&host(), now + Duration::from_secs(20));
        assert_eq!(
            unanswered.pending(&host()).map(|pending| &pending.phase),
            Some(&Phase::AskingDropped)
        );
        assert_eq!(unanswered.expire(now + Duration::from_secs(299)), []);
        assert_eq!(unanswered.expire(now + ASK_BOUND).len(), 1);
    }

    #[test]
    fn a_welcome_after_a_drop_with_an_unknown_asked_on_says_the_host_is_back() {
        let now = Instant::now();
        for asked_on in [None, Some("not-a-version")] {
            let mut updates = asked_with(now, asked_on);
            updates.on_drop(&host(), now);
            let spec = updates
                .on_welcome(&host(), Some("0.12.0"))
                .expect("the host is back");
            assert_eq!(spec.title, "box is back, still on 0.12.0", "{asked_on:?}");
            assert_eq!(spec.kind, ToastKind::Info);
            assert!(!updates.is_pending(&host()));
        }
        let mut unparsable_back = asked_with(now, Some("0.11.0"));
        unparsable_back.on_drop(&host(), now);
        let spec = unparsable_back
            .on_welcome(&host(), Some("not-a-version"))
            .expect("the host is back");
        assert_eq!(spec.title, "box is back, still on not-a-version");
    }

    #[test]
    fn a_busy_retry_goes_back_to_waiting_for_the_first_update() {
        let now = Instant::now();
        let mut updates = flagged_with(now, Some("0.11.0"));
        updates.on_drop(&host(), now);
        assert!(updates.on_welcome(&host(), Some("0.11.0")).is_some());
        let retry_at = now + Duration::from_secs(10);
        updates.request(
            &host(),
            AskedHost {
                name: "box",
                build_version: Some("0.11.0"),
            },
            "req-2".to_owned(),
            AfterUpdate::default(),
            retry_at,
        );
        let pending = updates.pending(&host()).expect("the retry is pending");
        assert_eq!(pending.request_id, "req-2");
        assert_eq!(pending.asked_on.as_deref(), Some("0.11.0"));
        assert_eq!(pending.back_on.as_deref(), Some("0.11.0"));
        assert!(pending.self_update_after);
        assert!(pending.expects_refusal);
        assert_eq!(pending.deadline, retry_at + ASK_BOUND);
        assert!(updates.is_pending(&host()));

        let spec = updates
            .on_refused(&host(), "req-2", "busy", Some(protocol::error_codes::BUSY))
            .expect("the busy refusal is ours");
        assert_eq!(spec.title, "box is already updating");
        assert_eq!(spec.kind, ToastKind::Info);
        assert!(!spec.sticky);
        assert_eq!(spec.detail, None);
        assert!(!updates.is_pending(&host()));
        assert!(updates.any_pending());
        let pending = updates
            .pending(&host())
            .expect("the first update still waits");
        assert_eq!(
            pending.phase,
            Phase::BackUnanswered {
                build_version: "0.11.0".to_owned()
            }
        );
        assert_eq!(pending.deadline, retry_at + ASK_BOUND);

        updates.on_drop(&host(), retry_at);
        let spec = updates
            .on_welcome(&host(), Some("0.12.0"))
            .expect("the first update's host came back updated");
        assert_eq!(spec.title, "box updated to 0.12.0");
        assert_eq!(spec.kind, ToastKind::Info);
        assert_eq!(
            updates.take_self_update(),
            Some((host(), "req-2".to_owned()))
        );
    }

    #[test]
    fn a_retry_refused_for_another_reason_ends_with_the_error() {
        let now = Instant::now();
        let mut updates = asked_with(now, Some("0.11.0"));
        updates.on_drop(&host(), now);
        assert!(updates.on_welcome(&host(), Some("0.11.0")).is_some());
        updates.request(
            &host(),
            AskedHost {
                name: "box",
                build_version: Some("0.11.0"),
            },
            "req-2".to_owned(),
            AfterUpdate::default(),
            now,
        );
        let spec = updates
            .on_refused(
                &host(),
                "req-2",
                "This host refused.",
                Some("update_refused"),
            )
            .expect("the refusal is ours");
        assert_eq!(spec.title, "box didn't update");
        assert_eq!(spec.detail.as_deref(), Some("This host refused."));
        assert_eq!(spec.kind, ToastKind::Error);
        assert!(spec.sticky);
        assert!(!updates.any_pending());
    }

    #[test]
    fn a_first_request_refused_as_busy_ends_with_the_error() {
        let now = Instant::now();
        let mut updates = asked_with(now, Some("0.11.0"));
        assert_eq!(
            updates
                .pending(&host())
                .and_then(|pending| pending.back_on.as_deref()),
            None
        );
        let spec = updates
            .on_refused(&host(), ID, "busy", Some(protocol::error_codes::BUSY))
            .expect("the refusal is ours");
        assert_eq!(spec.title, "box didn't update");
        assert_eq!(spec.detail.as_deref(), Some("busy"));
        assert_eq!(spec.kind, ToastKind::Error);
        assert!(spec.sticky);
        assert!(!updates.any_pending());
    }

    #[test]
    fn a_host_back_on_its_old_release_that_returns_updated_says_so() {
        let now = Instant::now();
        let mut updates = started(now);
        updates.on_drop(&host(), now);
        let old = updates
            .on_welcome(&host(), Some("0.11.0"))
            .expect("the host is back on the old release");
        assert_eq!(old.title, "box didn't update; it is still on 0.11.0");
        assert!(old.sticky);
        let deadline = updates.pending(&host()).map(|pending| pending.deadline);
        updates.on_drop(&host(), now + Duration::from_secs(30));
        let pending = updates
            .pending(&host())
            .expect("a drop keeps the old-release update");
        assert_eq!(
            pending.phase,
            Phase::BackOld {
                version: "0.12.0".to_owned(),
                build_version: "0.11.0".to_owned(),
            }
        );
        assert_eq!(Some(pending.deadline), deadline, "the deadline stays");
        assert_eq!(updates.on_welcome(&host(), Some("0.11.0")), None);
        let spec = updates
            .on_welcome(&host(), Some("0.12.0"))
            .expect("the host came back updated");
        assert_eq!(spec.title, "box updated to 0.12.0");
        assert_eq!(spec.kind, ToastKind::Info);
        assert!(!spec.sticky);
        assert!(!updates.any_pending());

        let mut expired = started(now);
        assert!(expired.on_welcome(&host(), Some("0.11.0")).is_some());
        expired.on_drop(&host(), now + Duration::from_secs(30));
        assert_eq!(expired.expire(now + RETURN_BOUND), []);
        assert!(!expired.any_pending(), "the bound ends it silently");
    }

    #[test]
    fn an_unanswered_host_back_on_a_protocol_break_counts_as_updated() {
        let now = Instant::now();
        let mut back = flagged_with(now, Some("0.11.0"));
        back.on_drop(&host(), now);
        assert!(back.on_welcome(&host(), Some("0.11.0")).is_some());
        assert_eq!(back.on_auth_failed(&host(), "bad token"), None);
        assert!(back.any_pending());
        let spec = back
            .on_auth_failed(&host(), NO_COMMON)
            .expect("the host runs a newer release");
        assert_eq!(spec.title, "box updated to a newer release");
        assert_eq!(spec.kind, ToastKind::Info);
        assert!(!spec.sticky);
        assert!(!back.any_pending());
        assert_eq!(back.take_self_update(), Some((host(), ID.to_owned())));

        let mut dropped = flagged_with(now, Some("0.11.0"));
        dropped.on_drop(&host(), now);
        let spec = dropped
            .on_auth_failed(&host(), NO_COMMON)
            .expect("the host runs a newer release");
        assert_eq!(spec.title, "box updated to a newer release");
        assert_eq!(dropped.take_self_update(), Some((host(), ID.to_owned())));

        let mut unflagged = asked_with(now, Some("0.11.0"));
        unflagged.on_drop(&host(), now);
        assert!(unflagged.on_welcome(&host(), Some("0.11.0")).is_some());
        assert_eq!(unflagged.on_auth_failed(&host(), NO_COMMON), None);
        assert!(
            unflagged.any_pending(),
            "an unflagged update owes no self-update"
        );
    }
}
