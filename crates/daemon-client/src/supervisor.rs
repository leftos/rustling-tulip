//! Locate and (if needed) spawn the rustling-tulipd binary, then return its
//! handshake to the caller.

use crate::listener_owner::{self, OwnerLookup};
use crate::logon_task::StartRoute;
#[cfg(windows)]
use crate::pinned_process::{OpenFailure, PinnedProcess};
use crate::profile::{Profile, ProfileRoots};
use crate::proof::{self, Proof};
use crate::{handshake_file_in, remove_handshake_holding_token};
use anyhow::{Context as _, anyhow};
use protocol::DaemonHandshake;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::sleep;
use tracing::{debug, info, warn};

/// The budget for one proof exchange, and for the shutdown request's answer.
pub const PROOF_TIMEOUT: Duration = Duration::from_millis(800);
// Bumped from 8s to 30s so a freshly-spawned daemon has time to finish
// `reattach_orphans` before the supervisor declares it stuck. Each
// per-session tracer reattach can take up to PIPE_CONNECT_TIMEOUT (15s)
// when the pipe is busy from a stale daemon connection — two sessions
// in that state already exceeds 8s.
pub const SPAWN_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_secs(8);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// The prefix of the file, under the watched config dir's `logs` folder, a
/// daemon this start spawned writes the error it failed to start with to. A
/// daemon launched through WMI gets the caller's environment but no stdio, so
/// its stderr cannot be captured, and the elevated folders are unreadable
/// from below; this file is the one channel left.
const START_FAILURE_FILE: &str = "daemon-start-failure";

enum ExistingDaemon {
    Compatible(DaemonHandshake),
    Incompatible(DaemonHandshake),
    StaleBinary(DaemonHandshake),
    OlderBuild(DaemonHandshake),
    NewerBuild(DaemonHandshake),
    /// `daemon.json` exists but this process may not read it: an elevated
    /// daemon labelled it High integrity, and this process runs below that.
    ElevatedUnreadable(DaemonIsElevated),
    Missing,
}

/// The shape of [`ExistingDaemon`] without its handshake, for the pure
/// [`action_for`] decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExistingKind {
    Compatible,
    Incompatible,
    StaleBinary,
    OlderBuild,
    NewerBuild,
    ElevatedUnreadable,
    Missing,
}

/// What [`ensure_running`] does about the daemon it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Reuse,
    RetireThenSpawn,
    Spawn,
    Refuse,
}

impl ExistingDaemon {
    fn kind(&self) -> ExistingKind {
        match self {
            Self::Compatible(_) => ExistingKind::Compatible,
            Self::Incompatible(_) => ExistingKind::Incompatible,
            Self::StaleBinary(_) => ExistingKind::StaleBinary,
            Self::OlderBuild(_) => ExistingKind::OlderBuild,
            Self::NewerBuild(_) => ExistingKind::NewerBuild,
            Self::ElevatedUnreadable(_) => ExistingKind::ElevatedUnreadable,
            Self::Missing => ExistingKind::Missing,
        }
    }

    fn handshake(&self) -> Option<&DaemonHandshake> {
        match self {
            Self::Compatible(h)
            | Self::Incompatible(h)
            | Self::StaleBinary(h)
            | Self::OlderBuild(h)
            | Self::NewerBuild(h) => Some(h),
            Self::ElevatedUnreadable(_) | Self::Missing => None,
        }
    }
}

/// A healthy daemon of this client's build whose protocol the client speaks
/// is reused whatever executable it runs. A protocol-incompatible daemon and a
/// daemon of an older build are retired; a daemon of a newer build, and an
/// elevated daemon whose handshake this process may not read, are never
/// touched, and the client refuses to go on.
fn action_for(existing: ExistingKind) -> Action {
    match existing {
        ExistingKind::Compatible | ExistingKind::StaleBinary => Action::Reuse,
        ExistingKind::Incompatible | ExistingKind::OlderBuild => Action::RetireThenSpawn,
        ExistingKind::NewerBuild | ExistingKind::ElevatedUnreadable => Action::Refuse,
        ExistingKind::Missing => Action::Spawn,
    }
}

/// What a client below an elevated daemon's integrity is told: the daemon is
/// unreachable from it, and how to reach or stop it. The daemon answers a
/// lower-integrity peer with the same text.
pub const ELEVATED_DAEMON_REFUSAL: &str = "this rustling-tulip daemon runs as administrator; \
     start this app or command as administrator to use it, or stop that daemon from an \
     elevated terminal with \"rustling-tulipd shutdown\"";

/// The refusal a client gets when reading `daemon.json` stays denied
/// ([`crate::read_handshake_file`]): the file carries an elevated daemon's
/// High integrity label, and this process is below it. Such a daemon is never
/// reaped, retired or spawned over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonIsElevated {
    /// An elevated daemon runs: it holds the config dir's instance lock.
    Running,
    /// No daemon runs, but the labelled handshake an elevated one left at
    /// this path could not be removed from this process.
    StaleHandshake(PathBuf),
}

impl std::fmt::Display for DaemonIsElevated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Running => f.write_str(ELEVATED_DAEMON_REFUSAL),
            Self::StaleHandshake(path) => write!(
                f,
                "a rustling-tulip daemon that ran as administrator left {} behind; delete it \
                 from an elevated terminal, then start the app again",
                path.display()
            ),
        }
    }
}

impl std::error::Error for DaemonIsElevated {}

/// A [`DaemonIsElevated`] error when `existing` is an elevated daemon's
/// handshake this process may not read, else `Ok`.
fn refuse_elevated(existing: &ExistingDaemon) -> anyhow::Result<()> {
    match existing {
        ExistingDaemon::ElevatedUnreadable(refusal) => Err(anyhow::Error::new(refusal.clone())),
        _ => Ok(()),
    }
}

/// The refusal an elevated client gets when an ordinary daemon of its account
/// runs and speaks none of its protocol versions. An elevated client never
/// retires an ordinary daemon, and never starts an elevated one beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrdinaryDaemonIncompatible;

impl std::fmt::Display for OrdinaryDaemonIncompatible {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "an ordinary rustling-tulip daemon is running that this app cannot talk to; stop it \
             from an ordinary terminal with \"rustling-tulipd shutdown\", then start this app again",
        )
    }
}

impl std::error::Error for OrdinaryDaemonIncompatible {}

/// The refusal an elevated caller gets when the daemon it located runs in the
/// ordinary profile of its account: stopping it asks for no elevation, so the
/// caller does not do it, and supervision never crosses integrity
/// ([`crate::may_stop`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DaemonIsOrdinary;

impl std::fmt::Display for DaemonIsOrdinary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "the running rustling-tulip daemon runs without administrator rights; stop it from an \
             ordinary terminal with \"rustling-tulipd shutdown\"",
        )
    }
}

impl std::error::Error for DaemonIsOrdinary {}

/// What an elevated caller does about the daemon it found in the ordinary
/// profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ElevatedStep {
    /// Use the ordinary daemon: it gives no elevation.
    Reuse,
    /// Stop: an ordinary daemon runs that the caller cannot talk to.
    Refuse(OrdinaryDaemonIncompatible),
    /// No ordinary daemon runs: go on to the elevated profile.
    UseElevatedProfile,
    /// An elevated daemon an older release left in the ordinary profile: it
    /// runs at the caller's own integrity, so the caller retires it, then
    /// goes on to the elevated profile.
    RetireThenUseElevatedProfile,
}

/// The profile of the daemon an elevated caller found in the ordinary
/// profile, as `read` from its process `pid`'s token. A read that fails is
/// logged and counts as ordinary, so the caller never retires a daemon whose
/// integrity it could not prove to be its own.
fn ordinary_daemon_profile(pid: u32, read: anyhow::Result<Profile>) -> Profile {
    read.unwrap_or_else(|err| {
        warn!(
            pid,
            err = %format!("{err:#}"),
            "could not read the integrity of the daemon in the ordinary profile; treating it as ordinary"
        );
        Profile::Ordinary
    })
}

/// What an elevated caller does about an ordinary daemon of kind `ordinary`
/// whose protocol it speaks when `protocol_ok`. A proven ordinary daemon is
/// reused whatever its build while the caller speaks its protocol, and
/// refused otherwise: an elevated caller never retires it (supervision never
/// crosses integrity) and never starts a daemon beside it. A proven daemon
/// whose process runs as `daemon_profile` Elevated is an older release's
/// elevated daemon left in the ordinary profile: it is the caller's own
/// integrity, so it is retired and the caller goes on to the elevated
/// profile. A handshake an elevated reader cannot read is not expected; it
/// counts as no daemon.
fn elevated_caller_action(
    ordinary: ExistingKind,
    protocol_ok: bool,
    daemon_profile: Profile,
) -> ElevatedStep {
    match ordinary {
        // A proven daemon running at the caller's own integrity, whatever its
        // build or protocol: an older release's elevated daemon.
        ExistingKind::Compatible
        | ExistingKind::StaleBinary
        | ExistingKind::OlderBuild
        | ExistingKind::NewerBuild
        | ExistingKind::Incompatible
            if daemon_profile == Profile::Elevated =>
        {
            ElevatedStep::RetireThenUseElevatedProfile
        }
        ExistingKind::Compatible | ExistingKind::StaleBinary => ElevatedStep::Reuse,
        ExistingKind::OlderBuild | ExistingKind::NewerBuild if protocol_ok => ElevatedStep::Reuse,
        ExistingKind::OlderBuild | ExistingKind::NewerBuild | ExistingKind::Incompatible => {
            ElevatedStep::Refuse(OrdinaryDaemonIncompatible)
        }
        ExistingKind::ElevatedUnreadable | ExistingKind::Missing => {
            ElevatedStep::UseElevatedProfile
        }
    }
}

/// [`elevated_caller_action`] for the daemon `existing` found in the ordinary
/// profile, running as `daemon_profile`, judged by a client speaking
/// `client_versions`.
fn elevated_step(
    existing: &ExistingDaemon,
    client_versions: &[u32],
    daemon_profile: Profile,
) -> ElevatedStep {
    let protocol_ok = existing
        .handshake()
        .is_some_and(|handshake| protocol_compatible(handshake, client_versions));
    elevated_caller_action(existing.kind(), protocol_ok, daemon_profile)
}

/// How a daemon's build version orders against the client's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildOrder {
    Older,
    Same,
    Newer,
}

/// Orders `daemon_build` (a handshake's `build_version`) against
/// `client_build` by semver; a missing or unparsable version counts as older.
fn build_order(daemon_build: &str, client_build: &semver::Version) -> BuildOrder {
    let Ok(daemon_build) = semver::Version::parse(daemon_build) else {
        return BuildOrder::Older;
    };
    match daemon_build.cmp(client_build) {
        std::cmp::Ordering::Less => BuildOrder::Older,
        std::cmp::Ordering::Equal => BuildOrder::Same,
        std::cmp::Ordering::Greater => BuildOrder::Newer,
    }
}

/// The refusal [`ensure_running`] hands back when the running daemon is a
/// newer build than the client: such a daemon is never retired, and the
/// client is the one to update.
#[derive(Debug)]
pub struct DaemonIsNewer {
    /// The running daemon's build version.
    pub daemon: String,
    /// This client's build version.
    pub client: String,
}

impl std::fmt::Display for DaemonIsNewer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "daemon is newer ({}) than this client ({}); update the client",
            self.daemon, self.client
        )
    }
}

impl std::error::Error for DaemonIsNewer {}

/// A [`DaemonIsNewer`] error when `existing` is a newer build than
/// `client_build`, else `Ok`.
fn refuse_newer(existing: &ExistingDaemon, client_build: &semver::Version) -> anyhow::Result<()> {
    match existing {
        ExistingDaemon::NewerBuild(handshake) => Err(anyhow::Error::new(DaemonIsNewer {
            daemon: handshake.build_version.clone(),
            client: client_build.to_string(),
        })),
        _ => Ok(()),
    }
}

/// Refuse a start for a newer daemon, an unreadable elevated one, or while an
/// update is being installed.
fn refuse_start(
    existing: &ExistingDaemon,
    client_build: &semver::Version,
    updating: bool,
) -> anyhow::Result<()> {
    refuse_newer(existing, client_build)?;
    refuse_elevated(existing)?;
    if updating {
        return Err(anyhow!(UPDATING_REFUSAL));
    }
    Ok(())
}

/// Why a daemon of `kind` is retired, for the retire log line.
fn retire_reason(kind: ExistingKind) -> &'static str {
    if kind == ExistingKind::OlderBuild {
        "older build"
    } else {
        "protocol mismatch"
    }
}

/// The handshake of `existing` when it is reused, logging the reuse with
/// `message` (or the different-build message for a stale binary).
fn reused_handshake(existing: &ExistingDaemon, message: &str) -> Option<DaemonHandshake> {
    if action_for(existing.kind()) != Action::Reuse {
        return None;
    }
    let handshake = existing.handshake()?.clone();
    let (port, protocol_version) = (handshake.port, handshake.protocol_version);
    if existing.kind() == ExistingKind::StaleBinary {
        info!(
            port,
            protocol_version, "reusing running daemon from a different build"
        );
    } else {
        info!(port, protocol_version, "{message}");
    }
    Some(handshake)
}

struct CurrentDaemonBinary {
    template: PathBuf,
    cached: PathBuf,
}

/// Global lock around the "check + spawn" sequence. Two [`ensure_running`]
/// calls in one process (a client's reconnect overlapping an attempt it
/// abandoned, or tests running in parallel) would otherwise both see "no
/// daemon" and both spawn one, leaving two daemons racing for the handshake
/// file and port. With the lock, the second caller awaits, then either
/// reuses the freshly-spawned daemon's handshake or (if the first call
/// failed) retries the spawn itself.
fn spawn_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Return the handshake of a healthy daemon this client can speak to,
/// spawning or replacing one when needed.
///
/// A daemon counts as running only when the listener on the port `daemon.json`
/// names proves it holds that file's token (`GET /proof`); a listener that
/// does not is treated as no daemon and is never sent the token.
///
/// `client_versions` lists the protocol versions the calling client speaks; a
/// running daemon is protocol-compatible when it speaks at least one of them.
/// `client_build` is the calling client's own build version (its
/// `CARGO_PKG_VERSION`), ordered by semver against the daemon's
/// `build_version`.
///
/// A proven daemon of the client's build with a compatible protocol is reused,
/// whatever executable it runs, and no local daemon binary is located unless
/// one has to be spawned. A protocol-incompatible daemon, and a daemon of an
/// older build (a missing or unparsable `build_version` counts as older), is
/// retired (graceful `/shutdown`, then a force kill through a handle pinned
/// before its proof) and a fresh one is spawned from the binary cache. A
/// daemon of a newer build is never retired, whatever its protocol.
/// Concurrent callers serialize on a process-wide lock so only one of them
/// spawns.
///
/// The caller's own integrity picks the profiles it looks in
/// ([`crate::profile::roots_to_probe`]). An ordinary caller uses the ordinary
/// profile only. An elevated caller first reuses a proven ordinary daemon of
/// its account whose protocol it speaks, whatever its build, and refuses one
/// it cannot talk to; only when none runs does it use the elevated profile,
/// whose protected folders it creates or checks first. Everything above about
/// retiring and spawning happens within the caller's own profile only, with
/// its binary cache.
///
/// # Errors
///
/// Fails with a [`DaemonIsNewer`] when the running daemon is a newer build
/// than this client, with a [`DaemonIsElevated`] when
/// [`crate::read_handshake_file`] refuses `daemon.json`, here or while waiting
/// for a spawned daemon, and with an [`OrdinaryDaemonIncompatible`] when an
/// elevated caller finds an ordinary daemon it cannot talk to. Fails when this
/// process's profile or folders cannot be resolved, the elevated profile's
/// protected folders are refused, `client_build` is not a semver version, the
/// daemon binary is needed but cannot be located or cached, a stale daemon
/// cannot be stopped, the spawn fails, or the new daemon does not report a
/// healthy handshake within the spawn timeout.
pub async fn ensure_running(
    client_versions: &[u32],
    client_build: &str,
) -> anyhow::Result<DaemonHandshake> {
    ensure_running_routed(client_versions, client_build, StartFor::Client).await
}

/// [`ensure_running`] for `rustling-tulipd bridge`, run over an SSH logon.
///
/// It reuses a daemon exactly as [`ensure_running`] does. Only when it would
/// start one, and this process runs in session 0 while its user also has an
/// interactive session on the host, it starts the daemon inside that logon
/// through the user's on-demand scheduled task (`\leftos\rustling-tulip\daemon-<SID>`),
/// so the daemon runs at the user's ordinary integrity with a working
/// Credential Manager vault, and returns the ordinary profile's daemon once
/// it reports ready within 20 seconds. When the task cannot be registered or
/// run, or no daemon appears in time, it starts the daemon here as
/// [`ensure_running`] does. The task is never stopped or deleted here.
///
/// # Errors
///
/// As [`ensure_running`]; a failure of the task route is logged and falls
/// back to the direct start.
pub async fn ensure_running_for_bridge(
    client_versions: &[u32],
    client_build: &str,
) -> anyhow::Result<DaemonHandshake> {
    ensure_running_routed(client_versions, client_build, StartFor::Bridge).await
}

/// Which caller [`ensure_running_routed`] starts a daemon for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartFor {
    /// The native client and every other caller: start the daemon here.
    Client,
    /// `rustling-tulipd bridge`: the logon task route first, when it applies.
    Bridge,
}

/// [`ensure_running_in`] for this process's profile and overrides, starting
/// a daemon the way `start_for` names.
async fn ensure_running_routed(
    client_versions: &[u32],
    client_build: &str,
    start_for: StartFor,
) -> anyhow::Result<DaemonHandshake> {
    let client_build = semver::Version::parse(client_build)
        .with_context(|| format!("this client's version {client_build:?} is not semver"))?;
    let client = Client {
        versions: client_versions,
        build: &client_build,
    };
    let caller = crate::profile::own_profile()?;
    let overrides = crate::profile::Overrides::from_env()?;
    let probed = crate::profile::roots_to_probe(caller, &overrides)?;
    let start_here = async |current: CurrentDaemonBinary, config_dirs: Vec<PathBuf>| {
        spawn_current_daemon(&current, &config_dirs, client_versions).await
    };
    match start_for {
        StartFor::Client => {
            ensure_running_in(
                client,
                &probed,
                &overrides,
                StartSteps {
                    route: || (StartRoute::Direct, 0),
                    locate_template: locate_daemon_binary,
                    start_task: async |_: PathBuf, _: u32| Ok(()),
                    wait_ordinary: async || Err(anyhow!("this caller starts no logon task")),
                    start_here,
                    running: || SystemProcesses.running(),
                },
            )
            .await
        }
        StartFor::Bridge => {
            let override_set = overrides != crate::profile::Overrides::default();
            ensure_running_in(
                client,
                &probed,
                &overrides,
                StartSteps {
                    route: || crate::logon_task::this_process_route(override_set),
                    locate_template: locate_daemon_binary,
                    start_task: async |template: PathBuf, session: u32| {
                        crate::logon_task::start_in_user_logon(&template, session).await
                    },
                    wait_ordinary: async || {
                        let ordinary = ordinary_config_dir(&overrides)?;
                        wait_for_handshake_among(
                            &[ordinary],
                            Some(client_versions),
                            crate::logon_task::LOGON_TASK_WAIT,
                            PROOF_TIMEOUT,
                            crate::read_handshake_file,
                            None,
                        )
                        .await
                    },
                    start_here,
                    running: || SystemProcesses.running(),
                },
            )
            .await
        }
    }
}

/// How [`ensure_running_in`] starts a daemon when none is reused.
struct StartSteps<R, L, T, W, H, P> {
    /// Decides the route, and the session the task runs in, once no ordinary
    /// daemon is reused and before the caller's own profile is touched.
    route: R,
    /// Locates the daemon template the task runs, without caching it.
    locate_template: L,
    /// Registers and runs the logon task for the template, in the session.
    start_task: T,
    /// Waits for the ordinary profile's ready daemon after the task ran.
    wait_ordinary: W,
    /// Starts the cached binary here and waits on every probed config dir.
    start_here: H,
    /// Lists the running processes, read once the spawn lock is held, to tell
    /// whether an update is being installed.
    running: P,
}

/// The ordinary profile's config dir under `overrides`.
fn ordinary_config_dir(overrides: &crate::profile::Overrides) -> anyhow::Result<PathBuf> {
    crate::profile::roots_to_probe(Profile::Ordinary, overrides)?
        .into_iter()
        .next()
        .map(|(_, roots)| roots.config)
        .ok_or_else(|| anyhow!("no ordinary profile to wait for a daemon in"))
}

/// Start a daemon by `route`: for [`StartRoute::LogonTask`], `start_task`
/// then `wait_ordinary` for the ordinary profile's ready daemon, which is
/// returned; when either fails, or for [`StartRoute::Direct`], `start_here`.
async fn start_daemon_routed(
    route: StartRoute,
    start_task: impl AsyncFnOnce() -> anyhow::Result<()>,
    wait_ordinary: impl AsyncFnOnce() -> anyhow::Result<DaemonHandshake>,
    start_here: impl AsyncFnOnce() -> anyhow::Result<DaemonHandshake>,
) -> anyhow::Result<DaemonHandshake> {
    if route == StartRoute::LogonTask {
        let started = match start_task().await {
            Ok(()) => wait_ordinary().await,
            Err(err) => Err(err),
        };
        match started {
            Ok(handshake) => {
                info!(
                    pid = handshake.pid,
                    port = handshake.port,
                    "daemon started in the user's logon"
                );
                return Ok(handshake);
            }
            Err(err) => warn!(
                err = %format!("{err:#}"),
                "could not start the daemon in the user's logon; starting it here"
            ),
        }
    }
    start_here().await
}

/// Return the handshake of a healthy daemon `client` can speak to among the
/// `probed` profiles (the caller's own last), starting one by `steps` when
/// none is reused; see [`ensure_running`].
async fn ensure_running_in<R, L, T, W, H, P>(
    client: Client<'_>,
    probed: &[(Profile, ProfileRoots)],
    overrides: &crate::profile::Overrides,
    steps: StartSteps<R, L, T, W, H, P>,
) -> anyhow::Result<DaemonHandshake>
where
    R: FnOnce() -> (StartRoute, u32),
    L: Fn() -> anyhow::Result<PathBuf>,
    T: AsyncFnOnce(PathBuf, u32) -> anyhow::Result<()>,
    W: AsyncFnOnce() -> anyhow::Result<DaemonHandshake>,
    H: AsyncFnOnce(CurrentDaemonBinary, Vec<PathBuf>) -> anyhow::Result<DaemonHandshake>,
    P: FnOnce() -> Vec<RunningExe>,
{
    let StartSteps {
        route,
        locate_template,
        start_task,
        wait_ordinary,
        start_here,
        running,
    } = steps;
    let client_versions = client.versions;
    let client_build = client.build;
    // The caller's own profile is the last one probed; any before it are
    // ordinary profiles an elevated caller may only reuse a daemon from.
    let Some(((own, own_roots), others)) = probed.split_last() else {
        return Err(anyhow!("no profile to look for a daemon in"));
    };
    let config_dirs: Vec<PathBuf> = probed
        .iter()
        .map(|(_, roots)| roots.config.clone())
        .collect();

    if let Some(handshake) = reuse_ordinary_daemon(others, client, false).await? {
        return Ok(handshake);
    }
    // Decided before the caller's own profile is touched: the task route
    // starts an ordinary daemon, so it never creates an elevated profile.
    let (route, session) = route();
    let elevated = *own == Profile::Elevated;
    // Whether the caller's own profile may be read: always for an ordinary
    // caller; for an elevated one only once its protected root is checked.
    // On the task route a root that does not exist yet is left uncreated and
    // unread (no daemon runs there); anything at its path is checked first.
    let own_readable = !elevated || route == StartRoute::Direct || own_root_exists(own_roots);
    if elevated && own_readable {
        // Before anything in this client creates or reads a folder of the
        // profile.
        crate::profile::ensure_protected(own_roots, overrides)?;
    }
    let classify_own = async |cached: Option<&Path>| {
        if own_readable {
            classify_existing_daemon(&own_roots.config, cached, client).await
        } else {
            ExistingDaemon::Missing
        }
    };
    let config_dir = &own_roots.config;
    let binaries_dir = &own_roots.binaries;
    // Best-effort: the running executable is compared against the path the
    // cache would hold only to log a reuse across builds; a binary is located
    // for real only to spawn.
    let expected = expected_daemon_path(binaries_dir);
    let cached = expected.as_deref();

    // Fast path: a healthy daemon that is reused.
    let existing = classify_own(cached).await;
    if let Some(handshake) = reused_handshake(&existing, "reusing running daemon") {
        return Ok(handshake);
    }

    // Slow path: a spawn or graceful replacement might be needed. Take the
    // global lock so concurrent callers serialize. Once we hold it, re-check
    // the handshake -- the caller ahead of us may have spawned the daemon
    // already, in any profile the spawn wait polls. An update being installed
    // is decided first, so no retire runs during it.
    let _guard = spawn_lock().lock().await;
    let updating = update_being_installed(&locate_template, running);
    if let Some(handshake) = reuse_ordinary_daemon(others, client, !updating).await? {
        return Ok(handshake);
    }
    let existing = classify_own(cached).await;
    if let Some(handshake) =
        reused_handshake(&existing, "reusing daemon spawned by concurrent caller")
    {
        return Ok(handshake);
    }
    refuse_start(&existing, client_build, updating)?;
    // Resolve before retiring, so a missing binary never leaves the user with
    // no daemon at all. The task route only locates the template; the binary
    // is cached (and an elevated root created) only for a start here.
    let (current, template) = if route == StartRoute::Direct {
        let current = resolve_current_daemon_binary(binaries_dir, elevated)?;
        let template = current.template.clone();
        (Some(current), template)
    } else {
        (None, locate_template()?)
    };
    if action_for(existing.kind()) == Action::RetireThenSpawn
        && let Some(handshake) = existing.handshake()
    {
        retire_daemon(
            config_dir,
            handshake,
            retire_reason(existing.kind()),
            client_versions,
        )
        .await?;
    }
    start_daemon_routed(
        route,
        async move || start_task(template, session).await,
        wait_ordinary,
        async move || {
            let current = if let Some(current) = current {
                current
            } else {
                if elevated {
                    // The task route left the root as it found it.
                    crate::profile::ensure_protected(own_roots, overrides)?;
                }
                resolve_current_daemon_binary(binaries_dir, elevated)?
            };
            start_here(current, config_dirs).await
        },
    )
    .await
}

/// Whether anything exists at the protected root path of `roots`.
fn own_root_exists(roots: &ProfileRoots) -> bool {
    roots
        .root
        .as_deref()
        .is_some_and(|root| fs::symlink_metadata(root).is_ok())
}

/// For an elevated caller: the handshake of a proven daemon in one of the
/// ordinary profiles `ordinary` that the caller reuses, `None` when none runs
/// there, or the [`OrdinaryDaemonIncompatible`] refusal. The one daemon ever
/// retired here is an elevated daemon an older release left in the ordinary
/// profile (the caller's own integrity), and only when `may_retire` (the
/// caller holds the spawn lock and no update is being installed); without it
/// such a daemon counts as none running, and the caller re-checks under the
/// lock or, during an update, refuses its start. Nothing is reaped or
/// spawned here. An ordinary caller passes no profile.
async fn reuse_ordinary_daemon(
    ordinary: &[(Profile, ProfileRoots)],
    client: Client<'_>,
    may_retire: bool,
) -> anyhow::Result<Option<DaemonHandshake>> {
    for (_, roots) in ordinary {
        let existing = classify_existing_daemon(&roots.config, None, client).await;
        let daemon_profile = existing.handshake().map_or(Profile::Ordinary, |handshake| {
            let pid = handshake.pid;
            match crate::profile::profile_of_process(pid) {
                Ok(Some(profile)) => profile,
                Ok(None) => {
                    debug!(
                        pid,
                        "the handshake names a pid no process has; treating it as ordinary"
                    );
                    Profile::Ordinary
                }
                Err(err) => ordinary_daemon_profile(pid, Err(err)),
            }
        });
        match elevated_step(&existing, client.versions, daemon_profile) {
            ElevatedStep::RetireThenUseElevatedProfile => {
                if may_retire && let Some(handshake) = existing.handshake() {
                    info!(
                        pid = handshake.pid,
                        port = handshake.port,
                        daemon_build = %handshake.build_version,
                        config_dir = %roots.config.display(),
                        "retiring an elevated daemon left in the ordinary profile"
                    );
                    retire_daemon_in(
                        &roots.config,
                        handshake,
                        PROOF_TIMEOUT,
                        SHUTDOWN_WAIT_TIMEOUT,
                        &listener_owner::listener_owner,
                    )
                    .await?;
                }
            }
            ElevatedStep::Reuse => {
                if let Some(handshake) = existing.handshake() {
                    info!(
                        port = handshake.port,
                        protocol_version = handshake.protocol_version,
                        daemon_build = %handshake.build_version,
                        "reusing an ordinary daemon from an elevated client"
                    );
                    return Ok(Some(handshake.clone()));
                }
            }
            ElevatedStep::Refuse(refusal) => return Err(anyhow::Error::new(refusal)),
            ElevatedStep::UseElevatedProfile => {
                if existing.kind() == ExistingKind::ElevatedUnreadable {
                    warn!(
                        config_dir = %roots.config.display(),
                        "an elevated client may not read the ordinary profile's daemon.json; using its own profile"
                    );
                }
            }
        }
    }
    Ok(None)
}

/// The daemon template and its copy in `binaries_dir`. An `elevated` caller
/// refuses a template whose bytes changed since its first copy.
fn resolve_current_daemon_binary(
    binaries_dir: &Path,
    elevated: bool,
) -> anyhow::Result<CurrentDaemonBinary> {
    let template = locate_daemon_binary()?;
    let pin = elevated.then_some(&ELEVATED_DAEMON_TEMPLATE);
    let cached = cache_daemon_binary(&template, binaries_dir, pin)?;
    Ok(CurrentDaemonBinary { template, cached })
}

/// Spawn `current` and wait for a ready handshake in any of `config_dirs`.
async fn spawn_current_daemon(
    current: &CurrentDaemonBinary,
    config_dirs: &[PathBuf],
    client_versions: &[u32],
) -> anyhow::Result<DaemonHandshake> {
    let cache_dir = current
        .cached
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("cached daemon binary has no parent dir"))?;

    // Reap any leftover daemon processes before spawning. We're in the slow
    // path because no healthy daemon was found, so any `rustling-tulipd.exe`
    // still running from this instance's binary cache is a stale instance —
    // most often a previous run that crashed without removing `daemon.json`,
    // or one that survived a `cargo build` retry. Scope the sweep to our
    // binary cache so e2e and regular launchers cannot reap each other.
    // Best-effort: failures log and don't block startup.
    reap_orphan_daemons(&cache_dir).await;

    info!(
        template = ?current.template,
        cached = ?current.cached,
        "spawning daemon from cache"
    );
    // The daemon needs to find rt-tracer.exe to spawn supervisors. Once we
    // start running it from the cache dir, the "sibling of current_exe()"
    // lookup no longer points at the install/target dir where rt-tracer is
    // shipped. Tell the daemon where the templates actually live.
    let template_dir = current
        .template
        .parent()
        .map(std::path::Path::to_path_buf)
        .ok_or_else(|| anyhow!("template has no parent dir"))?;
    let start_failure = start_failure_file(config_dirs)?;
    spawn_daemon(&current.cached, &template_dir, &start_failure).await?;

    let waited = wait_for_handshake(config_dirs, client_versions, Some(&start_failure)).await;
    // The file belongs to this start alone and nothing else reads it, so it
    // goes whichever way the wait ended.
    if let Err(err) = fs::remove_file(&start_failure)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        warn!(
            path = %start_failure.display(),
            %err,
            "could not remove the start-failure file"
        );
    }
    waited
}

/// This start's failure file, under the first config dir the wait watches.
///
/// The name carries this process's id and a counter of the starts it made, so
/// two starts of one client never read each other's file.
fn start_failure_file(config_dirs: &[PathBuf]) -> anyhow::Result<PathBuf> {
    static STARTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let config_dir = config_dirs
        .first()
        .ok_or_else(|| anyhow!("no config dir to watch for the daemon's handshake"))?;
    let start = STARTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(config_dir.join("logs").join(format!(
        "{START_FAILURE_FILE}-{}-{start}.txt",
        std::process::id()
    )))
}

/// The daemon's arguments at a client start: the file to write a failure to
/// start into, which the wait below reads.
fn daemon_start_args(start_failure: &Path) -> Vec<std::ffi::OsString> {
    vec![
        std::ffi::OsString::from("--start-failure-file"),
        start_failure.as_os_str().to_owned(),
    ]
}

/// Classify the daemon named by `daemon.json` in `config_dir`, within the
/// proof budget; see [`classify_existing_daemon_in`].
async fn classify_existing_daemon(
    config_dir: &Path,
    current_daemon: Option<&Path>,
    client: Client<'_>,
) -> ExistingDaemon {
    classify_existing_daemon_in(config_dir, current_daemon, client, PROOF_TIMEOUT).await
}

/// Classify the daemon named by `config_dir`'s `daemon.json`: read once, and
/// classified from that parsed copy only when its listener proves it holds
/// the copy's token. A file [`crate::read_handshake_file`] refuses is
/// [`ExistingDaemon::ElevatedUnreadable`]; anything else is
/// [`ExistingDaemon::Missing`].
async fn classify_existing_daemon_in(
    config_dir: &Path,
    current_daemon: Option<&Path>,
    client: Client<'_>,
    proof_budget: Duration,
) -> ExistingDaemon {
    match load_existing_if_alive(config_dir, proof_budget).await {
        HandshakeRead::Parsed(handshake) => classify_proven(handshake, current_daemon, client),
        HandshakeRead::Refused(refusal) => {
            warn!(
                config_dir = %config_dir.display(),
                %refusal,
                "daemon.json exists but reading it is denied; refusing"
            );
            ExistingDaemon::ElevatedUnreadable(refusal)
        }
        HandshakeRead::NoDaemon => ExistingDaemon::Missing,
    }
}

/// What the calling client is: the protocol versions it speaks and its own
/// build version.
#[derive(Clone, Copy)]
struct Client<'a> {
    versions: &'a [u32],
    build: &'a semver::Version,
}

/// Classify a proven daemon. A daemon of a newer or an older build than the
/// client is classified by that alone, whatever its protocol. Otherwise, with
/// no `current_daemon` to compare against, a daemon whose protocol is
/// compatible with the client's counts as compatible whatever executable it
/// runs; a daemon running another executable is still reused, so the
/// difference is reported at debug.
fn classify_proven(
    handshake: DaemonHandshake,
    current_daemon: Option<&Path>,
    client: Client<'_>,
) -> ExistingDaemon {
    let client_versions = client.versions;
    match build_order(&handshake.build_version, client.build) {
        BuildOrder::Newer => {
            warn!(
                daemon_build = %handshake.build_version,
                client_build = %client.build,
                pid = handshake.pid,
                port = handshake.port,
                "running daemon is a newer build than this client; leaving it running"
            );
            return ExistingDaemon::NewerBuild(handshake);
        }
        BuildOrder::Older => {
            info!(
                daemon_build = %handshake.build_version,
                client_build = %client.build,
                pid = handshake.pid,
                port = handshake.port,
                "running daemon is an older build than this client"
            );
            return ExistingDaemon::OlderBuild(handshake);
        }
        BuildOrder::Same => {}
    }
    if protocol_kind(&handshake, client_versions) != ExistingKind::Compatible {
        warn!(
            daemon_protocol = handshake.protocol_version,
            daemon_supported = ?handshake.supported(),
            client_supported = ?client_versions,
            port = handshake.port,
            pid = handshake.pid,
            "running daemon protocol is incompatible with this app"
        );
        return ExistingDaemon::Incompatible(handshake);
    }
    let Some(current_daemon) = current_daemon else {
        return ExistingDaemon::Compatible(handshake);
    };
    if running_daemon_matches_current_binary(handshake.pid, current_daemon) {
        ExistingDaemon::Compatible(handshake)
    } else {
        let (pid, port, protocol_version) =
            (handshake.pid, handshake.port, handshake.protocol_version);
        let current_daemon = current_daemon.display();
        debug!(pid, port, protocol_version, %current_daemon, "running daemon binary is not current");
        ExistingDaemon::StaleBinary(handshake)
    }
}

/// Whether the daemon behind `daemon` speaks at least one of `client_versions`.
fn protocol_compatible(daemon: &DaemonHandshake, client_versions: &[u32]) -> bool {
    daemon
        .supported()
        .iter()
        .any(|version| client_versions.contains(version))
}

/// The protocol half of the classification: [`ExistingKind::Compatible`] when
/// the daemon and the client share a protocol version, else
/// [`ExistingKind::Incompatible`].
fn protocol_kind(daemon: &DaemonHandshake, client_versions: &[u32]) -> ExistingKind {
    if protocol_compatible(daemon, client_versions) {
        ExistingKind::Compatible
    } else {
        ExistingKind::Incompatible
    }
}

fn running_daemon_matches_current_binary(pid: u32, expected: &Path) -> bool {
    let Some(actual) = process_exe(pid) else {
        debug!(pid, "could not inspect running daemon executable path");
        return false;
    };
    let is_current = daemon_exe_matches_expected(&actual, expected);
    if !is_current {
        let (actual, expected) = (actual.display(), expected.display());
        debug!(pid, %actual, %expected, "running daemon executable differs from current cached daemon");
    }
    is_current
}

fn process_exe(pid: u32) -> Option<PathBuf> {
    let pid = sysinfo::Pid::from_u32(pid);
    let process_refresh = sysinfo::ProcessRefreshKind::new().with_exe(sysinfo::UpdateKind::Always);
    let mut sys = sysinfo::System::new_with_specifics(
        sysinfo::RefreshKind::new().with_processes(process_refresh),
    );
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[pid]),
        true,
        process_refresh,
    );
    sys.process(pid)
        .and_then(|process| process.exe())
        .map(Path::to_path_buf)
}

fn daemon_exe_matches_expected(actual: &Path, expected: &Path) -> bool {
    normalize_process_path(actual) == normalize_process_path(expected)
}

/// Retire the daemon `handshake` names from `config_dir`'s `daemon.json`;
/// see [`retire_daemon_in`].
async fn retire_daemon(
    config_dir: &Path,
    handshake: &DaemonHandshake,
    reason: &str,
    client_versions: &[u32],
) -> anyhow::Result<()> {
    info!(
        pid = handshake.pid,
        port = handshake.port,
        protocol_version = handshake.protocol_version,
        daemon_build = %handshake.build_version,
        daemon_supported = ?handshake.supported(),
        client_supported = ?client_versions,
        reason,
        "retiring running daemon before spawning current version"
    );
    retire_daemon_in(
        config_dir,
        handshake,
        PROOF_TIMEOUT,
        SHUTDOWN_WAIT_TIMEOUT,
        &listener_owner::listener_owner,
    )
    .await
}

/// Retire exactly the daemon `handshake` (read from `config_dir`'s
/// `daemon.json`) names, as [`retire_daemon_in`] does: its pid is pinned and
/// its listener must prove the handshake's token, so another daemon is never
/// touched.
///
/// # Errors
///
/// As [`retire_daemon_in`].
pub async fn retire_daemon_named(
    config_dir: &Path,
    handshake: &DaemonHandshake,
) -> anyhow::Result<()> {
    retire_daemon_in(
        config_dir,
        handshake,
        PROOF_TIMEOUT,
        SHUTDOWN_WAIT_TIMEOUT,
        &listener_owner::listener_owner,
    )
    .await
}

/// Retire the daemon `handshake` (read from `config_dir`'s `daemon.json`)
/// names: pin its pid (Windows), open a connection, have the listener prove
/// it holds the token within `proof_budget`, then send the bearer `/shutdown`
/// on that connection. A daemon still alive after `shutdown_wait` is
/// force-stopped — through the pin on Windows, with `SIGTERM` elsewhere —
/// only when the pid `daemon.json` names owns the proven listener on the
/// handshake's port, as `owner` reads it; a lookup that fails counts as not
/// owned. `daemon.json` is removed only while it still holds this token.
///
/// # Errors
///
/// Fails when the listener does not prove itself (it is sent nothing and
/// nothing is killed), so the caller does not replace a daemon it could not
/// retire; when this client may not terminate the daemon, or the pid does
/// not own the proven listener, and it is still running after the shutdown
/// request; or when the force-stop fails. A pid that is no longer running is
/// `Ok`.
pub(crate) async fn retire_daemon_in(
    config_dir: &Path,
    handshake: &DaemonHandshake,
    proof_budget: Duration,
    shutdown_wait: Duration,
    owner: &OwnerLookup,
) -> anyhow::Result<()> {
    #[cfg(windows)]
    let pinned = match PinnedProcess::open(handshake.pid) {
        Ok(pinned) => Some(pinned),
        Err(OpenFailure::NotRunning) => {
            info!(
                pid = handshake.pid,
                "the daemon named by daemon.json is no longer running; nothing to retire"
            );
            remove_handshake_holding_token(config_dir, &handshake.auth_token).await;
            return Ok(());
        }
        Err(OpenFailure::NoRights(err)) => {
            warn!(
                pid = handshake.pid,
                %err,
                "this client may not terminate the daemon; asking it to shut down only"
            );
            None
        }
    };
    let stream = connect_then_prove(handshake, proof_budget).await?;
    // Only a pinned pid could be force-stopped, so only then is the table read.
    #[cfg(windows)]
    let owns = pinned.is_some() && owns_listener(owner, handshake);
    request_shutdown(stream, handshake, proof_budget).await;
    #[cfg(windows)]
    {
        match &pinned {
            Some(pinned) if owns => stop_pinned(pinned, handshake, shutdown_wait).await?,
            Some(_) => {
                warn!(
                    pid = handshake.pid,
                    port = handshake.port,
                    "the pid daemon.json names does not own the proven listener; asking it to shut down only"
                );
                stop_by_request_only(
                    handshake,
                    proof_budget,
                    shutdown_wait,
                    RequestOnly::NotOwner,
                )
                .await?;
            }
            None => {
                stop_by_request_only(
                    handshake,
                    proof_budget,
                    shutdown_wait,
                    RequestOnly::NoRights,
                )
                .await?;
            }
        }
    }
    #[cfg(not(windows))]
    stop_unpinned(handshake, proof_budget, shutdown_wait, owner).await?;
    remove_handshake_holding_token(config_dir, &handshake.auth_token).await;
    Ok(())
}

/// Whether the pid `handshake` names owns the listener on its port, as
/// `owner` reads it. A lookup that fails is logged and counts as not owned,
/// so an unreadable table never lets a force-stop through.
pub(crate) fn owns_listener(owner: &OwnerLookup, handshake: &DaemonHandshake) -> bool {
    match owner(handshake.port) {
        Ok(found) => found == Some(handshake.pid),
        Err(err) => {
            warn!(
                err = %format!("{err:#}"),
                pid = handshake.pid,
                port = handshake.port,
                "cannot read which process owns the daemon's listener; not force-stopping it"
            );
            false
        }
    }
}

/// A connection to the daemon's port opened before its listener proved,
/// within `proof_budget`, that it holds the token.
///
/// # Errors
///
/// Fails (logging why) with a [`NotProven`] when the connection could not be
/// opened or the proof failed: the daemon classified as proven stopped proving
/// itself.
async fn connect_then_prove(
    handshake: &DaemonHandshake,
    proof_budget: Duration,
) -> anyhow::Result<tokio::net::TcpStream> {
    let port = handshake.port;
    let stream = match proof::connect(port, proof_budget).await {
        Ok(stream) => stream,
        Err(err) => {
            info!(port, err = %format!("{err:#}"), "nothing listens on the daemon's port");
            return Err(anyhow::Error::new(NotProven {
                port,
                proof: Proof::Refused,
            }));
        }
    };
    let proof = proof::prove(port, &handshake.auth_token, proof_budget).await;
    if proof != Proof::Proven {
        info!(
            port,
            ?proof,
            "daemon.json names a listener that did not prove it holds the token; nothing to retire"
        );
        return Err(anyhow::Error::new(NotProven { port, proof }));
    }
    Ok(stream)
}

/// The refusal a retire hands back when the listener on `port` did not prove
/// it holds the token `daemon.json` named, carrying what the proof said.
#[derive(Debug)]
pub(crate) struct NotProven {
    /// The port `daemon.json` named.
    pub(crate) port: u16,
    /// What the listener answered when asked to prove itself.
    pub(crate) proof: Proof,
}

impl std::fmt::Display for NotProven {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the daemon on 127.0.0.1:{} stopped proving it holds its token while being retired; \
             not replacing it",
            self.port
        )
    }
}

impl std::error::Error for NotProven {}

/// Sends the bearer `/shutdown` on `stream`; a failure is logged, since the
/// wait that follows decides whether the daemon stopped.
async fn request_shutdown(
    stream: tokio::net::TcpStream,
    handshake: &DaemonHandshake,
    budget: Duration,
) {
    if let Err(err) =
        proof::post_shutdown(stream, handshake.port, &handshake.auth_token, budget).await
    {
        warn!(
            err = %format!("{err:#}"),
            pid = handshake.pid,
            port = handshake.port,
            "graceful daemon shutdown request failed"
        );
    }
}

/// Why a retire only asks the daemon to shut down and never force-stops it.
#[derive(Debug, Clone, Copy)]
enum RequestOnly {
    /// This client may not terminate the daemon's pid.
    #[cfg(windows)]
    NoRights,
    /// The pid `daemon.json` names does not own the proven listener.
    NotOwner,
}

/// Waits for a daemon this client will not terminate, for `why`, to stop
/// proving itself after its shutdown request.
///
/// # Errors
///
/// Fails, naming `why`, when it still proves itself after `shutdown_wait`.
async fn stop_by_request_only(
    handshake: &DaemonHandshake,
    proof_budget: Duration,
    shutdown_wait: Duration,
    why: RequestOnly,
) -> anyhow::Result<()> {
    if wait_until_unproven(handshake, proof_budget, shutdown_wait).await {
        return Ok(());
    }
    Err(match why {
        #[cfg(windows)]
        RequestOnly::NoRights => anyhow!(
            "the daemon (pid {}) did not stop after a shutdown request, and this client may not \
             terminate it",
            handshake.pid
        ),
        RequestOnly::NotOwner => anyhow!(
            "the daemon (pid {}) did not stop after a shutdown request, and its pid does not \
             own the proven listener on 127.0.0.1:{}, so it was not force-stopped",
            handshake.pid,
            handshake.port
        ),
    })
}

/// Waits for the pinned daemon to exit after its shutdown request, then
/// force-terminates it through the pin if it has not.
#[cfg(windows)]
async fn stop_pinned(
    pinned: &PinnedProcess,
    handshake: &DaemonHandshake,
    shutdown_wait: Duration,
) -> anyhow::Result<()> {
    if pinned.wait(shutdown_wait).await {
        return Ok(());
    }
    warn!(
        pid = handshake.pid,
        port = handshake.port,
        "daemon did not exit after graceful shutdown request; falling back to force-stopping daemon"
    );
    pinned.terminate()?;
    if !pinned.wait(shutdown_wait).await {
        warn!(
            pid = handshake.pid,
            "daemon did not exit after it was terminated"
        );
    }
    Ok(())
}

/// Waits for the daemon to stop proving itself after its shutdown request;
/// if it still does, proves it once more, and sends `SIGTERM` only when the
/// pid `daemon.json` names then owns the proven listener. Otherwise it waits
/// for the shutdown request alone to take effect.
#[cfg(not(windows))]
async fn stop_unpinned(
    handshake: &DaemonHandshake,
    proof_budget: Duration,
    shutdown_wait: Duration,
    owner: &OwnerLookup,
) -> anyhow::Result<()> {
    if wait_until_unproven(handshake, proof_budget, shutdown_wait).await {
        return Ok(());
    }
    if proof::prove(handshake.port, &handshake.auth_token, proof_budget).await != Proof::Proven {
        return Ok(());
    }
    // The lookup may block up to 3 s (the lsof deadline); stop and retire are
    // rare and already waiting on the daemon.
    if !owns_listener(owner, handshake) {
        warn!(
            pid = handshake.pid,
            port = handshake.port,
            "the pid daemon.json names does not own the proven listener; asking it to shut down only"
        );
        return stop_by_request_only(
            handshake,
            proof_budget,
            shutdown_wait,
            RequestOnly::NotOwner,
        )
        .await;
    }
    warn!(
        pid = handshake.pid,
        port = handshake.port,
        "daemon did not exit after graceful shutdown request; falling back to force-stopping daemon"
    );
    crate::kill_pid(handshake.pid).await?;
    if !wait_until_unproven(handshake, proof_budget, shutdown_wait).await {
        warn!(pid = handshake.pid, "daemon did not exit after kill -TERM");
    }
    Ok(())
}

/// Whether the daemon stopped proving it holds its token within `timeout`,
/// each proof given `proof_budget`.
async fn wait_until_unproven(
    handshake: &DaemonHandshake,
    proof_budget: Duration,
    timeout: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if proof::prove(handshake.port, &handshake.auth_token, proof_budget).await != Proof::Proven
        {
            return true;
        }
        sleep(POLL_INTERVAL).await;
    }
    false
}

/// Find every `rustling-tulipd*` process launched from this instance's binary
/// cache and kill it. Called from the spawn path; relies on the caller having
/// already verified no healthy daemon exists in the current config dir.
/// Skips our own pid as a belt-and-braces guard.
async fn reap_orphan_daemons(cache_dir: &Path) {
    let our_pid = std::process::id();
    let pids: Vec<u32> = enumerate_daemon_processes(cache_dir)
        .into_iter()
        .filter(|pid| *pid != our_pid)
        .collect();
    if pids.is_empty() {
        return;
    }
    info!(count = pids.len(), pids = ?pids, "reaping stale daemon processes");
    for pid in pids {
        if let Err(err) = crate::kill_pid(pid).await {
            warn!(pid, err = %format!("{err:#}"), "failed to reap stale daemon");
        }
    }
}

fn enumerate_daemon_processes(cache_dir: &Path) -> Vec<u32> {
    let process_refresh = sysinfo::ProcessRefreshKind::new().with_exe(sysinfo::UpdateKind::Always);
    let mut sys = sysinfo::System::new_with_specifics(
        sysinfo::RefreshKind::new().with_processes(process_refresh),
    );
    sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, process_refresh);
    let mut out = Vec::new();
    for (pid, proc_) in sys.processes() {
        if is_daemon_image(&proc_.name().to_string_lossy())
            && proc_.exe().is_some_and(|exe| path_is_under(exe, cache_dir))
        {
            out.push(pid.as_u32());
        }
    }
    out
}

/// Match `rustling-tulipd.exe`, `rustling-tulipd`, or any cached copy named
/// `rustling-tulipd-<hash>.exe`. The leading `-` after the stem prevents
/// matching unrelated processes that happen to share the prefix.
fn is_daemon_image(name: &str) -> bool {
    let stem = name
        .to_ascii_lowercase()
        .strip_suffix(".exe")
        .map_or_else(|| name.to_ascii_lowercase(), str::to_string);
    stem == "rustling-tulipd" || stem.starts_with("rustling-tulipd-")
}

fn path_is_under(path: &Path, root: &Path) -> bool {
    let path = normalize_process_path(path);
    let root = normalize_process_path(root);
    path == root || path.starts_with(&format!("{root}{}", std::path::MAIN_SEPARATOR))
}

#[cfg(windows)]
fn normalize_process_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let trimmed = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| raw.strip_prefix(r"\\?\").map(str::to_string))
        .unwrap_or(raw);
    trimmed.trim_end_matches('\\').to_ascii_lowercase()
}

#[cfg(not(windows))]
fn normalize_process_path(path: &Path) -> String {
    path.to_string_lossy().trim_end_matches('/').to_string()
}

/// The folder in an install that the installer stages an update into, and
/// that `apply-update` runs from while it swaps the install folder.
pub const STAGING_DIR: &str = ".staging";

/// One running process and the exe it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningExe {
    pub pid: u32,
    pub exe: PathBuf,
}

/// The running processes whose exe path could be read.
pub trait ProcessList {
    fn running(&self) -> Vec<RunningExe>;
}

/// This machine's processes, read through sysinfo.
#[derive(Debug, Clone, Copy)]
pub struct SystemProcesses;

impl ProcessList for SystemProcesses {
    fn running(&self) -> Vec<RunningExe> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System, UpdateKind};

        let refresh = ProcessRefreshKind::new().with_exe(UpdateKind::Always);
        let mut sys = System::new_with_specifics(RefreshKind::new().with_processes(refresh));
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh);
        sys.processes()
            .iter()
            .filter_map(|(pid, process)| {
                Some(RunningExe {
                    pid: pid.as_u32(),
                    exe: process.exe()?.to_path_buf(),
                })
            })
            .collect()
    }
}

/// Whether a process other than this one runs from `install`'s staging
/// folder: an update is past its launch and is being applied. A process list
/// sees every session, which a named mutex held in the updater's session does
/// not.
#[must_use]
pub fn staged_update_running(install: &Path, running: &[RunningExe]) -> bool {
    let own_pid = std::process::id();
    let staging = install.join(STAGING_DIR);
    running
        .iter()
        .filter(|process| process.pid != own_pid)
        .any(|process| path_is_under(&process.exe, &staging))
}

/// The error a client gets for a start it refuses while an update is being installed.
const UPDATING_REFUSAL: &str = "an update is being installed; try again in a moment";

/// Whether an update is being installed (Windows only): a process other
/// than this one runs from the staging folder beside the daemon binary
/// `locate` finds, so a daemon started now would run from a half-swapped
/// install folder. A binary that cannot be located counts as no update,
/// leaving it to the start, which fails on it.
fn update_being_installed<L, P>(locate: L, running: P) -> bool
where
    L: Fn() -> anyhow::Result<PathBuf>,
    P: FnOnce() -> Vec<RunningExe>,
{
    #[cfg(windows)]
    if let Ok(template) = locate()
        && let Some(install) = template.parent()
        && staged_update_running(install, &running())
    {
        warn!(
            install = %install.display(),
            "an update is being installed; not starting a daemon"
        );
        return true;
    }
    #[cfg(not(windows))]
    let _ = (locate, running);
    false
}

/// The handshake in `config_dir`'s `daemon.json`, read once, when the listener
/// on its port proves it holds its token; [`HandshakeRead::Refused`] when
/// reading the file is refused; [`HandshakeRead::NoDaemon`] otherwise.
async fn load_existing_if_alive(config_dir: &Path, proof_budget: Duration) -> HandshakeRead {
    let path = handshake_file_in(config_dir);
    let parsed = match try_load_handshake(&path, crate::read_handshake_file).await {
        HandshakeRead::Parsed(parsed) => parsed,
        other => return other,
    };
    let port = parsed.port;
    match proof::prove(port, &parsed.auth_token, proof_budget).await {
        Proof::Proven => HandshakeRead::Parsed(parsed),
        proof @ (Proof::Unproven | Proof::NoResponse) => {
            info!(
                port,
                ?proof,
                "daemon.json names a listener that did not prove it holds the token; treating it as no daemon"
            );
            HandshakeRead::NoDaemon
        }
        Proof::Refused => {
            debug!(port, "stale handshake, nothing listens on its port");
            HandshakeRead::NoDaemon
        }
    }
}

/// Locate the shipped `rustling-tulipd` binary (the template the cache copies
/// from).
///
/// Looks next to the current executable first (production install), then in
/// the workspace's `target/debug` and `target/release` (dev). An elevated
/// caller looks only next to its own executable.
///
/// # Errors
///
/// Fails, naming every path it tried, when none of them holds the binary, or
/// when the caller's profile cannot be read.
pub(crate) fn locate_daemon_binary() -> anyhow::Result<PathBuf> {
    let caller = crate::profile::own_profile()?;
    let current_exe = std::env::current_exe().ok();
    locate_daemon_binary_in(caller, current_exe.as_deref(), dev_workspace_root)
}

/// [`locate_daemon_binary`] for a `caller` running `current_exe`, with the dev
/// workspace root from `dev_root`. An elevated caller never searches the dev
/// workspace: a workspace build is a folder an ordinary process can write.
fn locate_daemon_binary_in(
    caller: Profile,
    current_exe: Option<&Path>,
    dev_root: impl FnOnce() -> anyhow::Result<PathBuf>,
) -> anyhow::Result<PathBuf> {
    let exe_name = if cfg!(windows) {
        "rustling-tulipd.exe"
    } else {
        "rustling-tulipd"
    };

    // 1. Sibling of the current executable (production install).
    let sibling = current_exe
        .and_then(Path::parent)
        .map(|dir| dir.join(exe_name));
    if let Some(candidate) = &sibling
        && candidate.is_file()
    {
        return Ok(candidate.clone());
    }

    if caller == Profile::Elevated {
        let looked = sibling.as_deref().map_or_else(
            || format!("<exe_dir>/{exe_name}"),
            |path| path.display().to_string(),
        );
        return Err(anyhow!(
            "rustling-tulipd binary not found at {looked}. An elevated caller runs only the \
             daemon installed beside it, never a workspace build."
        ));
    }

    // 2. Workspace target dir (dev).
    let workspace_root = dev_root()?;
    let dev_candidate = workspace_root.join("target").join("debug").join(exe_name);
    if dev_candidate.is_file() {
        return Ok(dev_candidate);
    }
    let release_candidate = workspace_root.join("target").join("release").join(exe_name);
    if release_candidate.is_file() {
        return Ok(release_candidate);
    }

    Err(anyhow!(
        "rustling-tulipd binary not found. Looked in:\n  \
         - <exe_dir>/{exe_name}\n  \
         - {}\n  \
         - {}\n\
         Run `cargo build -p daemon` from the workspace root.",
        dev_candidate.display(),
        release_candidate.display(),
    ))
}

/// Workspace root this crate was compiled in, rebuilt from the compile-time
/// `CARGO_MANIFEST_DIR` (`<root>/crates/daemon-client`).
pub(crate) fn dev_workspace_root() -> anyhow::Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("could not resolve workspace root from CARGO_MANIFEST_DIR"))
}

/// The content-addressed cache file name for `template`, whose contents are
/// `bytes`: `<stem>-<hash prefix>[.<ext>]`.
fn cached_file_name(template: &Path, bytes: &[u8]) -> String {
    let hash = hash_prefix(bytes);
    let stem = template
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("rustling-tulipd");
    let extension = template
        .extension()
        .map(|e| e.to_string_lossy().into_owned());
    match extension.as_deref() {
        Some(ext) if !ext.is_empty() => format!("{stem}-{hash}.{ext}"),
        _ => format!("{stem}-{hash}"),
    }
}

/// Where the cached copy of `template` lives in `binaries_dir`, or would once
/// cached, without copying anything into the cache.
fn cached_daemon_path(template: &Path, binaries_dir: &Path) -> anyhow::Result<PathBuf> {
    let bytes =
        fs::read(template).with_context(|| format!("reading template {}", template.display()))?;
    Ok(binaries_dir.join(cached_file_name(template, &bytes)))
}

/// Best effort: the path in `binaries_dir` this build's daemon runs from, so a
/// running daemon from a different build can be told apart. `None` when no
/// local daemon binary is found, which only skips that comparison.
fn expected_daemon_path(binaries_dir: &Path) -> Option<PathBuf> {
    locate_daemon_binary()
        .and_then(|template| cached_daemon_path(&template, binaries_dir))
        .inspect_err(|err| debug!("not comparing the running daemon's build: {err:#}"))
        .ok()
}

/// Copy the daemon template into the content-addressed cache `cache_dir` and
/// return the cached path. Spawning from the cached copy means the shipped
/// template can be replaced (rebuild, NSIS reinstall) without colliding with a
/// running daemon — the running process retains a handle on the cached file,
/// the shipped one is unlocked. The cache is the profile's binaries dir
/// ([`crate::profile::ProfileRoots::binaries`]), shared with the daemon's
/// `binary_cache` module and pruned by the daemon at startup.
///
/// With a `pin` (an elevated client), the bytes read here, the ones hashed and
/// written, are checked against the template's hash at the client's first
/// copy, and a template changed since is refused.
fn cache_daemon_binary(
    template: &Path,
    cache_dir: &Path,
    pin: Option<&DaemonTemplatePin>,
) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(cache_dir)
        .with_context(|| format!("creating cache dir {}", cache_dir.display()))?;

    let bytes =
        fs::read(template).with_context(|| format!("reading template {}", template.display()))?;
    if let Some(pin) = pin {
        pin.check(template, &bytes)?;
    }
    let filename = cached_file_name(template, &bytes);
    let cached = cache_dir.join(&filename);

    if cached.exists() {
        debug!(cached = %cached.display(), "daemon binary cache: hit");
        return Ok(cached);
    }

    let tmp = cache_dir.join(format!("{filename}.tmp"));
    fs::write(&tmp, &bytes).with_context(|| format!("writing {}", tmp.display()))?;
    // `fs::write` yields a non-executable 0644 file on Unix; without the
    // template's mode the spawned daemon fails with EACCES. No-op on Windows.
    let template_perms = fs::metadata(template)
        .with_context(|| format!("reading template metadata {}", template.display()))?
        .permissions();
    fs::set_permissions(&tmp, template_perms)
        .with_context(|| format!("setting permissions on {}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, &cached) {
        if cached.exists() {
            let _ = fs::remove_file(&tmp);
            return Ok(cached);
        }
        return Err(err)
            .with_context(|| format!("renaming {} to {}", tmp.display(), cached.display()));
    }
    info!(cached = %cached.display(), "daemon binary cache: populated");
    Ok(cached)
}

/// The SHA-256 of the daemon template an elevated client copied first. The
/// template's folder is one an ordinary process can write, so the client
/// trusts its bytes only as they were at that first copy.
pub(crate) struct DaemonTemplatePin(std::sync::Mutex<Option<Vec<u8>>>);

impl DaemonTemplatePin {
    pub(crate) const fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    /// Pin the hash of `bytes`, read from `template`, at the first call; on
    /// every later call, refuse bytes whose hash differs.
    fn check(&self, template: &Path, bytes: &[u8]) -> anyhow::Result<()> {
        let digest = Sha256::digest(bytes).to_vec();
        let mut pinned = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match pinned.as_deref() {
            None => {
                *pinned = Some(digest);
                Ok(())
            }
            Some(first) if first == digest.as_slice() => Ok(()),
            Some(_) => {
                let folder = template.parent().unwrap_or(template);
                Err(anyhow!(
                    "the daemon template in {} changed since this elevated client first copied \
                     it; refusing to start it. Start the app again as administrator to use the \
                     new build.",
                    folder.display()
                ))
            }
        }
    }
}

/// This process's pin, used when the caller is elevated.
static ELEVATED_DAEMON_TEMPLATE: DaemonTemplatePin = DaemonTemplatePin::new();

fn hash_prefix(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex.truncate(16);
    hex
}

#[cfg(windows)]
async fn spawn_daemon(
    bin: &std::path::Path,
    template_dir: &std::path::Path,
    start_failure: &Path,
) -> anyhow::Result<()> {
    spawn_daemon_with(
        bin,
        &daemon_start_args(start_failure),
        template_dir,
        crate::wmi_launch::launch,
    )
    .await
    .map(drop)
}

/// How long the WMI launch may take before the daemon is spawned inside the
/// caller's job instead.
#[cfg(windows)]
const WMI_LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Starts the daemon outside the caller's job and returns its pid: with
/// `CREATE_BREAKAWAY_FROM_JOB`, else (the job forbids breakaway) through
/// `launch_outside_job`, else inside the caller's job, so it always starts.
///
/// An SSH session, a terminal, an IDE task runner or a supervisor can run its
/// command in a job that kills every process in it when it closes, and the
/// daemon (with every tracer it starts) must outlive whoever started it.
#[cfg(windows)]
async fn spawn_daemon_with(
    bin: &std::path::Path,
    args: &[std::ffi::OsString],
    template_dir: &std::path::Path,
    launch_outside_job: impl FnOnce(
        &std::path::Path,
        &[std::ffi::OsString],
        &std::path::Path,
    ) -> anyhow::Result<u32>
    + Send
    + 'static,
) -> anyhow::Result<u32> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    let flags = CREATE_NO_WINDOW | DETACHED_PROCESS;
    match spawn_daemon_with_flags(bin, args, template_dir, flags | CREATE_BREAKAWAY_FROM_JOB) {
        Ok(child) => {
            info!("daemon launched with breakaway from the caller's job");
            return Ok(child.pid());
        }
        Err(err) if is_access_denied(&err) => {}
        Err(err) => return Err(err.context("failed to spawn daemon")),
    }
    match launch_bounded(bin, args, template_dir, launch_outside_job).await {
        Ok(pid) => {
            info!("daemon launched through WMI, outside the caller's job (it forbids breakaway)");
            return Ok(pid);
        }
        Err(err) => warn!("the WMI launch of the daemon failed: {err:#}"),
    }
    let child = spawn_daemon_with_flags(bin, args, template_dir, flags)
        .context("failed to spawn daemon")?;
    info!("daemon launched inside the caller's job (WMI launch failed)");
    Ok(child.pid())
}

/// True when `err` is `CreateProcessW` failing with `ERROR_ACCESS_DENIED`,
/// which it returns when the caller's job forbids breakaway.
#[cfg(windows)]
fn is_access_denied(err: &anyhow::Error) -> bool {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    err.downcast_ref::<windows::core::Error>()
        .is_some_and(|os| os.code() == ERROR_ACCESS_DENIED.to_hresult())
}

/// Runs `launch` on a blocking thread, so a slow WMI call never stalls the
/// caller's runtime, and gives up after [`WMI_LAUNCH_TIMEOUT`].
#[cfg(windows)]
async fn launch_bounded(
    bin: &std::path::Path,
    args: &[std::ffi::OsString],
    template_dir: &std::path::Path,
    launch: impl FnOnce(
        &std::path::Path,
        &[std::ffi::OsString],
        &std::path::Path,
    ) -> anyhow::Result<u32>
    + Send
    + 'static,
) -> anyhow::Result<u32> {
    let bin = bin.to_path_buf();
    let args = args.to_vec();
    let template_dir = template_dir.to_path_buf();
    let task = tokio::task::spawn_blocking(move || launch(&bin, &args, &template_dir));
    match tokio::time::timeout(WMI_LAUNCH_TIMEOUT, task).await {
        Ok(Ok(launched)) => launched,
        Ok(Err(join)) => Err(anyhow!("the WMI launch task ended abnormally: {join}")),
        Err(_) => Err(anyhow!(
            "timed out after {} s",
            WMI_LAUNCH_TIMEOUT.as_secs()
        )),
    }
}

/// Starts the daemon through [`crate::spawn_detached`], so it inherits none
/// of the caller's handles: a `bridge` run under sshd holds inheritable
/// copies of the SSH channel's pipes, and a daemon holding one would keep the
/// ssh session open after the bridge exits. Its std handles are the NUL device
/// ([`DAEMON_STD_HANDLES`]). The environment is the caller's
/// plus `RUSTLING_TULIP_BIN_TEMPLATES`, the working directory the caller's.
/// The returned child is not awaited: dropping it leaves the daemon running.
#[cfg(windows)]
fn spawn_daemon_with_flags(
    bin: &std::path::Path,
    args: &[std::ffi::OsString],
    template_dir: &std::path::Path,
    creation_flags: u32,
) -> anyhow::Result<crate::spawn_detached::OwnedChild> {
    crate::spawn_detached::spawn_detached(
        bin,
        args,
        &[(
            std::ffi::OsString::from("RUSTLING_TULIP_BIN_TEMPLATES"),
            template_dir.as_os_str().to_owned(),
        )],
        &[],
        creation_flags,
        DAEMON_STD_HANDLES,
    )
}

/// The daemon's std handles: the NUL device, as `Stdio::null()` gave it, and
/// the only handle it inherits.
#[cfg(windows)]
const DAEMON_STD_HANDLES: crate::spawn_detached::StdHandles =
    crate::spawn_detached::StdHandles::Nul;

/// The daemon's command line: `bin`, its start arguments, the templates
/// directory in the environment, and null stdio, in a process group of its
/// own, so a signal to the caller's group (a terminal's Ctrl-C, a hang-up)
/// never reaches the daemon.
#[cfg(not(windows))]
fn daemon_command(
    bin: &std::path::Path,
    args: &[std::ffi::OsString],
    template_dir: &std::path::Path,
) -> std::process::Command {
    use std::os::unix::process::CommandExt as _;
    let mut cmd = std::process::Command::new(bin);
    cmd.args(args);
    cmd.env("RUSTLING_TULIP_BIN_TEMPLATES", template_dir);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.process_group(0);
    cmd
}

/// Starts the daemon in a process group of its own, then hands the child to a
/// reaper thread: the wait keeps it from staying a zombie while the client
/// runs, and the client outlives neither a failure to start the thread nor an
/// exiting daemon.
#[cfg(not(windows))]
#[expect(
    clippy::unused_async,
    reason = "async in step with the Windows spawn, which awaits the WMI launch"
)]
async fn spawn_daemon(
    bin: &std::path::Path,
    template_dir: &std::path::Path,
    start_failure: &Path,
) -> anyhow::Result<()> {
    let mut cmd = daemon_command(bin, &daemon_start_args(start_failure), template_dir);
    let mut child = cmd.spawn().context("failed to spawn daemon")?;
    let pid = child.id();
    let reaper = std::thread::Builder::new()
        .name("daemon-reaper".into())
        .spawn(move || match child.wait() {
            Ok(status) => debug!(pid, %status, "the daemon ended"),
            Err(err) => warn!("waiting on the daemon (pid {pid}) failed: {err:#}"),
        });
    if let Err(err) = reaper {
        warn!("could not start the daemon reaper thread: {err:#}; the daemon runs unreaped");
    }
    Ok(())
}

/// What reading `daemon.json` found.
#[derive(Debug)]
enum HandshakeRead {
    /// The file parsed as a handshake.
    Parsed(DaemonHandshake),
    /// Reading the file stays denied: an elevated daemon wrote it with a High
    /// integrity label, and this process is below that.
    Refused(DaemonIsElevated),
    /// No file, or one that cannot be read or parsed for another reason.
    NoDaemon,
}

/// How the supervisor reads `daemon.json`: [`crate::read_handshake_file`],
/// which tests replace.
type HandshakeReader = fn(&Path) -> Result<crate::HandshakeFile, DaemonIsElevated>;

/// Read `path` with `read` off the async runtime, since a denied read is
/// retried with pauses.
async fn try_load_handshake(path: &Path, read: HandshakeReader) -> HandshakeRead {
    let owned = path.to_owned();
    match tokio::task::spawn_blocking(move || read(&owned)).await {
        Ok(file) => classify_read(file),
        Err(err) => {
            warn!(path = %path.display(), %err, "the daemon.json read task failed");
            HandshakeRead::NoDaemon
        }
    }
}

/// Classify what [`crate::read_handshake_file`] found in `daemon.json`.
fn classify_read(file: Result<crate::HandshakeFile, DaemonIsElevated>) -> HandshakeRead {
    match file {
        Ok(crate::HandshakeFile::Bytes(bytes)) => serde_json::from_slice::<DaemonHandshake>(&bytes)
            .map_or(HandshakeRead::NoDaemon, HandshakeRead::Parsed),
        Ok(crate::HandshakeFile::Missing(_) | crate::HandshakeFile::Failed(_)) => {
            HandshakeRead::NoDaemon
        }
        Err(refusal) => HandshakeRead::Refused(refusal),
    }
}

/// Wait for the `daemon.json` of any of `config_dirs` to name a ready daemon;
/// see [`wait_for_handshake_among`].
async fn wait_for_handshake(
    config_dirs: &[PathBuf],
    client_versions: &[u32],
    start_failure: Option<&Path>,
) -> anyhow::Result<DaemonHandshake> {
    wait_for_handshake_among(
        config_dirs,
        Some(client_versions),
        SPAWN_WAIT_TIMEOUT,
        PROOF_TIMEOUT,
        crate::read_handshake_file,
        start_failure,
    )
    .await
}

/// What [`wait_for_daemon_handshake`] found.
#[derive(Debug, Clone)]
pub enum HandshakeWait {
    /// A daemon proved it holds its token in time; its handshake.
    Answered(DaemonHandshake),
    /// No daemon proved itself within the wait.
    NoAnswer,
    /// The wait ended early on a refusal, such as an elevated daemon's
    /// `daemon.json` this process may not read; the reason.
    Refused(String),
}

/// Wait up to `timeout` for the `daemon.json` in `config_dir` to name a
/// daemon that proves it holds the file's token, whatever protocol versions it
/// speaks. For a process that started a daemon it does not supervise, so the
/// client it starts next finds that daemon proven and reuses it.
pub async fn wait_for_daemon_handshake(config_dir: &Path, timeout: Duration) -> HandshakeWait {
    let waited = wait_for_handshake_among(
        std::slice::from_ref(&config_dir.to_path_buf()),
        None,
        timeout,
        PROOF_TIMEOUT,
        crate::read_handshake_file,
        None,
    )
    .await;
    match waited {
        Ok(handshake) => HandshakeWait::Answered(handshake),
        Err(err) if err.is::<DaemonIsElevated>() => HandshakeWait::Refused(format!("{err:#}")),
        Err(_) => HandshakeWait::NoAnswer,
    }
}

/// The error a daemon that failed to start left in its start-failure file
/// `path`, when the file is there and holds more than whitespace.
async fn start_failure_error(path: &Path) -> Option<anyhow::Error> {
    let text = tokio::fs::read_to_string(path).await.ok()?;
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    warn!(
        path = %path.display(),
        "the daemon wrote a start-failure file; giving up on the handshake"
    );
    Some(anyhow!("the daemon failed to start: {text}"))
}

/// The handshake `path` holds when its listener proves it holds the token and
/// speaks one of `client_versions` (any protocol when `None`). A proven but
/// incompatible daemon is warned about once per wait (`warned` remembers it).
///
/// # Errors
///
/// The [`DaemonIsElevated`] refusal when `read` refuses the file: an elevated
/// daemon won the start, and no wait makes it readable.
async fn ready_handshake(
    path: &Path,
    client_versions: Option<&[u32]>,
    warned: &mut bool,
    proof_budget: Duration,
    read: HandshakeReader,
) -> Result<Option<DaemonHandshake>, DaemonIsElevated> {
    let parsed = match try_load_handshake(path, read).await {
        HandshakeRead::Parsed(parsed) => parsed,
        HandshakeRead::Refused(refusal) => return Err(refusal),
        HandshakeRead::NoDaemon => return Ok(None),
    };
    if proof::prove(parsed.port, &parsed.auth_token, proof_budget).await != Proof::Proven {
        return Ok(None);
    }
    if client_versions.is_none_or(|versions| protocol_compatible(&parsed, versions)) {
        return Ok(Some(parsed));
    }
    if !*warned {
        warn!(
            port = parsed.port,
            daemon_supported = ?parsed.supported(),
            client_supported = ?client_versions,
            "daemon.json names a daemon that speaks none of this client's protocol versions; still waiting"
        );
        *warned = true;
    }
    Ok(None)
}

/// [`wait_for_handshake_among`] over the one dir `config_dir`.
#[cfg(test)]
async fn wait_for_handshake_in(
    config_dir: &Path,
    client_versions: &[u32],
    timeout: Duration,
    proof_budget: Duration,
    read: HandshakeReader,
    start_failure: Option<&Path>,
) -> anyhow::Result<DaemonHandshake> {
    wait_for_handshake_among(
        std::slice::from_ref(&config_dir.to_path_buf()),
        Some(client_versions),
        timeout,
        proof_budget,
        read,
        start_failure,
    )
    .await
}

/// Wait up to `timeout` for the `daemon.json` (read with `read`) of any of
/// `config_dirs`, polled in order each round, to name a daemon that proves it
/// holds the file's token and speaks one of `client_versions` (any protocol
/// when `None`); the first ready one wins. Every profile the caller may use is polled, since a daemon
/// started through WMI may not run with the caller's token. A stale file
/// never satisfies the wait; the daemon's pid need not be the one this client
/// spawned. A file `read` refuses ends the wait at once with that
/// [`DaemonIsElevated`] refusal, and so does a non-blank start-failure file at
/// `start_failure`, which names the error the daemon failed to start with.
async fn wait_for_handshake_among(
    config_dirs: &[PathBuf],
    client_versions: Option<&[u32]>,
    timeout: Duration,
    proof_budget: Duration,
    read: HandshakeReader,
    start_failure: Option<&Path>,
) -> anyhow::Result<DaemonHandshake> {
    let paths: Vec<PathBuf> = config_dirs
        .iter()
        .map(|dir| handshake_file_in(dir))
        .collect();
    let started = tokio::time::Instant::now();
    let deadline = started + timeout;
    let mut next_progress = started + Duration::from_secs(1);
    let mut warned_incompatible = false;
    while tokio::time::Instant::now() < deadline {
        for path in &paths {
            let ready = ready_handshake(
                path,
                client_versions,
                &mut warned_incompatible,
                proof_budget,
                read,
            )
            .await;
            let ready = match ready {
                Ok(ready) => ready,
                Err(refusal) => {
                    warn!(%refusal, "wait_for_handshake: an elevated daemon's handshake is refused; giving up");
                    return Err(anyhow::Error::new(refusal));
                }
            };
            if let Some(parsed) = ready {
                info!(
                    elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    port = parsed.port,
                    protocol_version = parsed.protocol_version,
                    handshake = %path.display(),
                    "wait_for_handshake: daemon ready"
                );
                return Ok(parsed);
            }
        }
        if let Some(path) = start_failure
            && let Some(err) = start_failure_error(path).await
        {
            return Err(err);
        }
        let now = tokio::time::Instant::now();
        if now >= next_progress {
            // One-line tick per second so we can see exactly how long the
            // supervisor waited vs when the daemon actually appeared. Without
            // this the only signal was a single failure message at timeout.
            let mut handshake_exists = false;
            for path in &paths {
                handshake_exists |= tokio::fs::try_exists(path).await.unwrap_or(false);
            }
            debug!(
                elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                handshake_exists, "wait_for_handshake: still waiting"
            );
            next_progress = now + Duration::from_secs(1);
        }
        sleep(POLL_INTERVAL).await;
    }
    if let Some(path) = start_failure
        && let Some(err) = start_failure_error(path).await
    {
        return Err(err);
    }
    warn!(
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        timeout_secs = timeout.as_secs(),
        "daemon never reported handshake"
    );
    Err(anyhow!("daemon failed to start within the timeout"))
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    #[cfg(unix)]
    use super::daemon_command;
    use super::{
        Action, Client, DaemonIsElevated, ElevatedStep, ExistingDaemon, ExistingKind,
        HandshakeRead, OrdinaryDaemonIncompatible, action_for, classify_existing_daemon_in,
        classify_proven, classify_read, daemon_exe_matches_expected, dev_workspace_root,
        elevated_caller_action, elevated_step, is_daemon_image, ordinary_daemon_profile,
        path_is_under, protocol_compatible, protocol_kind, refuse_elevated, refuse_newer,
        wait_for_handshake_in,
    };
    use super::{
        CurrentDaemonBinary, DaemonTemplatePin, START_FAILURE_FILE, StartSteps,
        cache_daemon_binary, daemon_start_args, ensure_running_in, locate_daemon_binary_in,
        start_daemon_routed,
    };
    #[cfg(windows)]
    use super::{spawn_daemon, spawn_daemon_with, spawn_daemon_with_flags};
    use crate::HandshakeFile;
    use crate::listener_owner;
    use crate::logon_task::StartRoute;
    use crate::profile::{Overrides, Profile, profiles_to_probe, roots_to_probe_in};
    use crate::supervisor::retire_daemon_in;
    use crate::test_fakes::{
        FakeListener, ScratchDir, block_on, handshake_naming, stand_in, write_daemon_json,
    };
    use protocol::DaemonHandshake;
    use std::cell::Cell;
    #[cfg(windows)]
    use std::ffi::OsString;
    #[cfg(windows)]
    use std::io::{Read as _, Write as _};
    #[cfg(windows)]
    use std::os::windows::io::AsRawHandle as _;
    use std::path::Path;
    #[cfg(windows)]
    use std::process::Stdio;
    use std::time::Duration;
    #[cfg(windows)]
    use std::time::Instant;
    #[cfg(windows)]
    use tracing::warn;
    #[cfg(windows)]
    use windows::Win32::Foundation::{CloseHandle, HANDLE, STILL_ACTIVE};
    #[cfg(windows)]
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT,
        JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_LIMIT_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    };
    #[cfg(windows)]
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_TERMINATE, TerminateProcess,
    };
    #[cfg(windows)]
    use windows::core::{BOOL, PCWSTR};

    const SUPPORTED: &[u32] = protocol::SUPPORTED_PROTOCOL_VERSIONS;
    /// Only a hang guard: no test asserts how long anything took.
    const HANG_GUARD: Duration = Duration::from_secs(10);
    /// The client's build version: this crate's, which is the workspace's.
    const CLIENT_BUILD: &str = env!("CARGO_PKG_VERSION");

    /// The calling client: speaking [`SUPPORTED`], built as [`CLIENT_BUILD`].
    fn client() -> Client<'static> {
        static BUILD: std::sync::OnceLock<semver::Version> = std::sync::OnceLock::new();
        Client {
            versions: SUPPORTED,
            build: BUILD.get_or_init(|| {
                semver::Version::parse(CLIENT_BUILD).expect("the crate version is semver")
            }),
        }
    }

    /// What the direct start hands back in the bridge's route tests.
    fn started_here() -> DaemonHandshake {
        handshake_naming(7777, 1, "started-here", SUPPORTED)
    }

    /// The daemon binary's file name on this platform.
    const DAEMON_EXE: &str = if cfg!(windows) {
        "rustling-tulipd.exe"
    } else {
        "rustling-tulipd"
    };

    #[test]
    fn elevated_daemon_lookup_never_uses_the_dev_workspace() {
        let scratch = ScratchDir::new("elevated-dev-lookup");
        let app_dir = scratch.0.join("app");
        std::fs::create_dir_all(&app_dir).expect("create the app dir");
        let caller_exe = app_dir.join("rustling-tulip-native.exe");
        let workspace = scratch.0.join("workspace");
        let dev_daemon = workspace.join("target").join("debug").join(DAEMON_EXE);
        std::fs::create_dir_all(dev_daemon.parent().expect("dev daemon has a parent"))
            .expect("create the dev target dir");
        std::fs::write(&dev_daemon, b"daemon").expect("write the dev daemon");

        let ordinary = locate_daemon_binary_in(Profile::Ordinary, Some(&caller_exe), || {
            Ok(workspace.clone())
        })
        .expect("an ordinary caller finds the workspace build");
        assert_eq!(ordinary, dev_daemon);

        let searched = Cell::new(false);
        let err = locate_daemon_binary_in(Profile::Elevated, Some(&caller_exe), || {
            searched.set(true);
            Ok(workspace.clone())
        })
        .expect_err("an elevated caller must not run a workspace build");
        assert!(!searched.get(), "the dev workspace was searched");
        let message = format!("{err:#}");
        assert!(
            !message.contains(&workspace.display().to_string()),
            "the refusal must not offer the workspace, got: {message}"
        );
        assert!(
            message.contains(&app_dir.join(DAEMON_EXE).display().to_string()),
            "the refusal must name where it looked, got: {message}"
        );
    }

    #[test]
    fn elevated_client_refuses_a_daemon_template_changed_since_its_first_copy() {
        let scratch = ScratchDir::new("daemon-template-pin");
        let install = scratch.0.join("install");
        std::fs::create_dir_all(&install).expect("create the install dir");
        let template = install.join(DAEMON_EXE);
        std::fs::write(&template, b"daemon v1").expect("write the template");
        let cache = scratch.0.join("binaries");
        let pin = DaemonTemplatePin::new();

        let first =
            cache_daemon_binary(&template, &cache, Some(&pin)).expect("the first copy is made");
        assert_eq!(
            cache_daemon_binary(&template, &cache, Some(&pin)).expect("the same bytes copy"),
            first
        );

        std::fs::write(&template, b"daemon v2, written after elevation")
            .expect("overwrite the template");
        let err = cache_daemon_binary(&template, &cache, Some(&pin))
            .expect_err("a changed template must be refused");
        let message = format!("{err:#}");
        assert!(
            message.contains(&install.display().to_string()),
            "the refusal must name the template's folder, got: {message}"
        );

        // An ordinary client copies the rebuilt template as before.
        let rebuilt =
            cache_daemon_binary(&template, &cache, None).expect("an ordinary client copies it");
        assert_ne!(rebuilt, first);
    }

    #[test]
    fn the_bridge_returns_the_ordinary_daemon_the_task_started() {
        let ordinary = ScratchDir::new("bridge-task-ok");
        let fake = FakeListener::proving("task-token");
        let task_ran = Cell::new(false);
        let here = Cell::new(false);
        let got = block_on(start_daemon_routed(
            StartRoute::LogonTask,
            async || {
                // The task's daemon reports ready in the ordinary profile.
                let handshake = handshake_naming(4242, fake.port, "task-token", SUPPORTED);
                write_daemon_json(&ordinary.0, &handshake);
                task_ran.set(true);
                Ok(())
            },
            async || {
                wait_for_handshake_in(
                    &ordinary.0,
                    SUPPORTED,
                    HANG_GUARD,
                    HANG_GUARD,
                    crate::read_handshake_file,
                    None,
                )
                .await
            },
            async || {
                here.set(true);
                Ok(started_here())
            },
        ))
        .expect("the task's daemon is returned");
        assert!(task_ran.get(), "the task was never run");
        assert!(!here.get(), "a daemon was started here as well");
        assert_eq!((got.pid, got.port), (4242, fake.port));
    }

    #[test]
    fn the_bridge_falls_back_to_a_direct_start_when_the_task_daemon_never_appears() {
        let ordinary = ScratchDir::new("bridge-task-silent");
        let task_ran = Cell::new(false);
        let got = block_on(start_daemon_routed(
            StartRoute::LogonTask,
            async || {
                // Registered and run, but no logon runs it: no daemon appears.
                task_ran.set(true);
                Ok(())
            },
            async || {
                wait_for_handshake_in(
                    &ordinary.0,
                    SUPPORTED,
                    Duration::from_millis(300),
                    HANG_GUARD,
                    crate::read_handshake_file,
                    None,
                )
                .await
            },
            async || Ok(started_here()),
        ))
        .expect("the direct start's daemon is returned");
        assert!(task_ran.get(), "the task route was never tried");
        assert_eq!(got.auth_token, "started-here");
    }

    #[test]
    fn the_bridge_falls_back_when_the_task_cannot_be_registered() {
        let tried = Cell::new(false);
        let waited = Cell::new(false);
        let got = block_on(start_daemon_routed(
            StartRoute::LogonTask,
            async || {
                tried.set(true);
                Err(anyhow::anyhow!(
                    "schtasks /Create failed (exit code: 1): ERROR: Access is denied."
                ))
            },
            async || {
                waited.set(true);
                Err(anyhow::anyhow!("not reached"))
            },
            async || Ok(started_here()),
        ))
        .expect("the direct start's daemon is returned");
        assert!(tried.get(), "the task route was never tried");
        assert!(!waited.get(), "waited for a task that was never registered");
        assert_eq!(got.auth_token, "started-here");
    }

    #[test]
    fn the_bridge_reuses_a_running_daemon_without_touching_the_task() {
        let scratch = ScratchDir::new("bridge-fast-path");
        let fake = FakeListener::proving("good-token");
        let config = scratch.0.join("config");
        std::fs::create_dir_all(&config).expect("create the config dir");
        write_daemon_json(
            &config,
            &handshake_naming(4242, fake.port, "good-token", SUPPORTED),
        );
        let overrides = Overrides {
            config: Some(config),
            binaries: Some(scratch.0.join("binaries")),
            ..Overrides::default()
        };
        let probed = roots_to_probe_in(
            Profile::Ordinary,
            &overrides,
            &scratch.0.join("roaming"),
            &scratch.0.join("local"),
        );
        let touched = Cell::new(false);
        let got = block_on(ensure_running_in(
            client(),
            &probed,
            &overrides,
            StartSteps {
                route: || (StartRoute::LogonTask, 1),
                locate_template: || {
                    touched.set(true);
                    Ok(scratch.0.join("rustling-tulipd.exe"))
                },
                start_task: async |_: std::path::PathBuf, _: u32| {
                    touched.set(true);
                    Ok(())
                },
                wait_ordinary: async || {
                    touched.set(true);
                    Err(anyhow::anyhow!("not reached"))
                },
                start_here: async |_: CurrentDaemonBinary, _: Vec<std::path::PathBuf>| {
                    Err(anyhow::anyhow!("no daemon is started"))
                },
                running: Vec::new,
            },
        ))
        .expect("the running daemon is reused");
        assert!(!touched.get(), "the task was touched for a running daemon");
        assert_eq!((got.pid, got.port), (4242, fake.port));
    }

    #[cfg(windows)]
    #[test]
    fn a_staged_update_refuses_a_start_but_not_a_reuse() {
        use super::{RunningExe, STAGING_DIR};
        use std::path::PathBuf;

        let scratch = ScratchDir::new("staged-update-refuses-a-start");
        let config = scratch.0.join("config");
        std::fs::create_dir_all(&config).expect("create the config dir");
        let overrides = Overrides {
            config: Some(config.clone()),
            binaries: Some(scratch.0.join("binaries")),
            ..Overrides::default()
        };
        let probed = roots_to_probe_in(
            Profile::Ordinary,
            &overrides,
            &scratch.0.join("roaming"),
            &scratch.0.join("local"),
        );
        let install = scratch.0.join("install");
        let updating = || {
            vec![RunningExe {
                pid: std::process::id().wrapping_add(1),
                exe: install.join(STAGING_DIR).join("rustling-tulipd.exe"),
            }]
        };
        let touched = Cell::new(false);
        let refused = block_on(ensure_running_in(
            client(),
            &probed,
            &overrides,
            StartSteps {
                route: || (StartRoute::Direct, 0),
                locate_template: || Ok(install.join("rustling-tulipd.exe")),
                start_task: async |_: PathBuf, _: u32| {
                    touched.set(true);
                    Ok(())
                },
                wait_ordinary: async || {
                    touched.set(true);
                    Err(anyhow::anyhow!("not reached"))
                },
                start_here: async |_: CurrentDaemonBinary, _: Vec<PathBuf>| {
                    touched.set(true);
                    Err(anyhow::anyhow!("no daemon is started"))
                },
                running: updating,
            },
        ))
        .expect_err("no daemon is started while an update is installed");
        assert!(
            format!("{refused:#}").contains("an update is being installed; try again in a moment"),
            "{refused:#}"
        );
        assert!(!touched.get(), "a start was attempted during the update");
        assert!(
            !scratch.0.join("binaries").exists(),
            "the template was copied during the update"
        );

        let fake = FakeListener::proving("good-token");
        write_daemon_json(
            &config,
            &handshake_naming(4242, fake.port, "good-token", SUPPORTED),
        );
        let reused = block_on(ensure_running_in(
            client(),
            &probed,
            &overrides,
            StartSteps {
                route: || (StartRoute::Direct, 0),
                locate_template: || Ok(install.join("rustling-tulipd.exe")),
                start_task: async |_: PathBuf, _: u32| {
                    touched.set(true);
                    Ok(())
                },
                wait_ordinary: async || {
                    touched.set(true);
                    Err(anyhow::anyhow!("not reached"))
                },
                start_here: async |_: CurrentDaemonBinary, _: Vec<PathBuf>| {
                    touched.set(true);
                    Err(anyhow::anyhow!("no daemon is started"))
                },
                running: updating,
            },
        ))
        .expect("the running daemon is reused during an update");
        assert!(!touched.get(), "a start was attempted for a running daemon");
        assert_eq!((reused.pid, reused.port), (4242, fake.port));
    }

    #[cfg(windows)]
    #[test]
    fn update_being_installed_reads_the_staging_folder() {
        use super::{RunningExe, STAGING_DIR, update_being_installed};
        use std::path::PathBuf;

        let scratch = ScratchDir::new("update-being-installed-reads-staging");
        let install = scratch.0.join("install");
        let template = install.join("rustling-tulipd.exe");
        let staged = RunningExe {
            pid: std::process::id().wrapping_add(1),
            exe: install.join(STAGING_DIR).join("rustling-tulipd.exe"),
        };
        assert!(
            update_being_installed(|| Ok(template.clone()), || vec![staged.clone()]),
            "a process running from staging is an update being installed"
        );
        let own = RunningExe {
            pid: std::process::id(),
            exe: install.join(STAGING_DIR).join("rustling-tulipd.exe"),
        };
        assert!(
            !update_being_installed(|| Ok(template.clone()), || vec![own]),
            "this process's own staging exe is not an update"
        );
        let outside = RunningExe {
            pid: std::process::id().wrapping_add(1),
            exe: install.join("rustling-tulipd.exe"),
        };
        assert!(
            !update_being_installed(|| Ok(template.clone()), || vec![outside]),
            "a process outside staging is not an update"
        );
        assert!(
            !update_being_installed(
                || -> anyhow::Result<PathBuf> { Err(anyhow::anyhow!("no template")) },
                || vec![staged],
            ),
            "a binary that cannot be located counts as no update"
        );
    }

    #[test]
    fn the_task_route_leaves_the_elevated_profile_untouched() {
        let scratch = ScratchDir::new("bridge-elevated-untouched");
        let local = scratch.0.join("local");
        let probed = roots_to_probe_in(
            Profile::Elevated,
            &Overrides::default(),
            &scratch.0.join("roaming"),
            &local,
        );
        let (_, elevated) = probed.last().expect("an elevated caller's own profile");
        let elevated = elevated.clone();
        let fake = FakeListener::proving("task-token");
        let task_ran = Cell::new(false);
        let got = block_on(ensure_running_in(
            client(),
            &probed,
            &Overrides::default(),
            StartSteps {
                route: || (StartRoute::LogonTask, 1),
                locate_template: || Ok(scratch.0.join("template").join("rustling-tulipd.exe")),
                start_task: async |_: std::path::PathBuf, _: u32| {
                    task_ran.set(true);
                    Ok(())
                },
                wait_ordinary: async || {
                    Ok(handshake_naming(4242, fake.port, "task-token", SUPPORTED))
                },
                start_here: async |_: CurrentDaemonBinary, _: Vec<std::path::PathBuf>| {
                    Err(anyhow::anyhow!("no daemon is started here"))
                },
                running: Vec::new,
            },
        ))
        .expect("the task's ordinary daemon is returned");
        assert!(task_ran.get(), "the task route was never taken");
        assert_eq!((got.pid, got.port), (4242, fake.port));
        for (name, folder) in [
            (
                "root",
                elevated
                    .root
                    .clone()
                    .expect("an elevated profile has a root"),
            ),
            ("config", elevated.config.clone()),
            ("binaries", elevated.binaries.clone()),
        ] {
            assert!(
                !folder.exists(),
                "the task route created the elevated profile's {name}: {}",
                folder.display()
            );
        }
    }

    /// A handshake of `build` speaking `supported_versions`.
    fn of_build(build: &str, supported_versions: &[u32]) -> DaemonHandshake {
        DaemonHandshake {
            build_version: build.to_owned(),
            ..handshake(supported_versions[0], supported_versions)
        }
    }

    /// What `ensure_running` does about a proven `daemon`, judged by [`client`].
    fn action_on(daemon: DaemonHandshake) -> (ExistingKind, Action) {
        let kind = classify_proven(daemon, None, client()).kind();
        (kind, action_for(kind))
    }

    fn handshake(protocol_version: u32, supported_versions: &[u32]) -> DaemonHandshake {
        DaemonHandshake {
            protocol_version,
            port: 40123,
            auth_token: "token".to_owned(),
            pid: 7,
            supported_versions: supported_versions.to_vec(),
            build_version: CLIENT_BUILD.to_owned(),
        }
    }

    #[test]
    fn reuses_compatible() {
        assert_eq!(action_for(ExistingKind::Compatible), Action::Reuse);
    }

    #[test]
    fn reuses_stale_binary() {
        assert_eq!(action_for(ExistingKind::StaleBinary), Action::Reuse);
    }

    #[test]
    fn retires_incompatible() {
        assert_eq!(
            action_for(ExistingKind::Incompatible),
            Action::RetireThenSpawn
        );
    }

    #[test]
    fn missing_spawns() {
        assert_eq!(action_for(ExistingKind::Missing), Action::Spawn);
    }

    /// A `daemon.json` whose read is denied is an elevated daemon this
    /// process is below, never "no daemon": it is refused with the text that
    /// names how to reach it, and never reaped, retired or spawned over.
    #[test]
    fn an_access_denied_handshake_read_is_an_elevated_daemon_and_refused() {
        assert!(
            matches!(
                classify_read(Err(DaemonIsElevated::Running)),
                HandshakeRead::Refused(DaemonIsElevated::Running)
            ),
            "a refused read is not a missing daemon"
        );
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert!(matches!(
            classify_read(Ok(HandshakeFile::Missing(missing))),
            HandshakeRead::NoDaemon
        ));
        assert!(matches!(
            classify_read(Ok(HandshakeFile::Bytes(b"not json".to_vec()))),
            HandshakeRead::NoDaemon
        ));
        let bytes = serde_json::to_vec(&handshake(25, &[25])).expect("serialize a handshake");
        assert!(matches!(
            classify_read(Ok(HandshakeFile::Bytes(bytes))),
            HandshakeRead::Parsed(_)
        ));

        assert_eq!(
            action_for(ExistingKind::ElevatedUnreadable),
            Action::Refuse,
            "no reap, no retire, no spawn"
        );
        let existing = ExistingDaemon::ElevatedUnreadable(DaemonIsElevated::Running);
        assert_eq!(existing.kind(), ExistingKind::ElevatedUnreadable);
        assert!(existing.handshake().is_none(), "nothing to retire");
        let refusal = refuse_elevated(&existing).expect_err("an elevated daemon is refused");
        assert!(refusal.downcast_ref::<DaemonIsElevated>().is_some());
        assert_eq!(
            format!("{refusal:#}"),
            "this rustling-tulip daemon runs as administrator; start this app or command as \
             administrator to use it, or stop that daemon from an elevated terminal with \
             \"rustling-tulipd shutdown\""
        );
        assert!(refuse_elevated(&ExistingDaemon::Missing).is_ok());
    }

    /// A client that lost the start race to an elevated daemon gets that
    /// daemon's refusal from the spawn wait as soon as the file is refused,
    /// not the generic timeout once the wait runs out.
    #[test]
    fn spawn_wait_returns_the_elevated_refusal() {
        fn refused(_path: &Path) -> Result<HandshakeFile, DaemonIsElevated> {
            Err(DaemonIsElevated::Running)
        }
        let scratch = ScratchDir::new("wait-elevated");
        write_daemon_json(
            &scratch.0,
            &handshake_naming(4242, 1, "elevated-token", SUPPORTED),
        );

        let err = block_on(wait_for_handshake_in(
            &scratch.0, SUPPORTED, HANG_GUARD, HANG_GUARD, refused, None,
        ))
        .expect_err("a refused handshake ends the wait");

        assert_eq!(
            err.downcast_ref::<DaemonIsElevated>(),
            Some(&DaemonIsElevated::Running),
            "the wait returns the refusal, not a timeout: {err:#}"
        );
    }

    #[test]
    fn dev_fallback_root_is_workspace_root() {
        let root = dev_workspace_root().expect("workspace root resolves");
        let manifest = root.join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest)
            .unwrap_or_else(|e| format!("<unreadable {}: {e}>", manifest.display()));
        assert!(
            text.lines().any(|line| line.trim() == "[workspace]"),
            "{} has no [workspace] table: {text}",
            manifest.display()
        );
    }

    #[test]
    fn current_protocol_is_compatible_with_itself() {
        let daemon = handshake(
            protocol::PROTOCOL_VERSION,
            protocol::SUPPORTED_PROTOCOL_VERSIONS,
        );
        assert!(protocol_compatible(
            &daemon,
            protocol::SUPPORTED_PROTOCOL_VERSIONS
        ));
    }

    #[test]
    fn zero_protocol_is_not_compatible() {
        assert!(!protocol_compatible(
            &handshake(0, &[]),
            protocol::SUPPORTED_PROTOCOL_VERSIONS
        ));
    }

    #[test]
    fn native_client_retires_daemon_that_speaks_only_an_older_version() {
        let daemon = handshake(24, &[24]);
        assert_eq!(
            action_for(protocol_kind(&daemon, &[25])),
            Action::RetireThenSpawn
        );
    }

    #[test]
    fn native_client_reuses_daemon_speaking_25() {
        let daemon = handshake(25, &[25]);
        assert!(protocol_compatible(&daemon, &[25]));
        assert_eq!(action_for(protocol_kind(&daemon, &[25])), Action::Reuse);
    }

    #[test]
    fn a_compatible_daemon_of_an_older_build_is_retired() {
        for older in ["0.0.1", "0.0.1-alpha"] {
            assert_eq!(
                action_on(of_build(older, SUPPORTED)),
                (ExistingKind::OlderBuild, Action::RetireThenSpawn),
                "daemon build {older}"
            );
        }
    }

    #[test]
    fn a_daemon_of_a_newer_build_is_never_retired() {
        for supported in [SUPPORTED, &[0]] {
            let daemon = of_build("999.0.0", supported);
            assert_eq!(
                action_on(daemon.clone()),
                (ExistingKind::NewerBuild, Action::Refuse),
                "daemon speaking {supported:?}"
            );
            let refusal = refuse_newer(&classify_proven(daemon, None, client()), client().build)
                .expect_err("a newer daemon is refused");
            assert_eq!(
                refusal.to_string(),
                format!(
                    "daemon is newer (999.0.0) than this client ({CLIENT_BUILD}); update the client"
                )
            );
        }
    }

    #[test]
    fn a_daemon_of_the_same_build_is_reused() {
        assert_eq!(
            action_on(of_build(CLIENT_BUILD, SUPPORTED)),
            (ExistingKind::Compatible, Action::Reuse)
        );
        assert_eq!(
            action_on(of_build(CLIENT_BUILD, &[0])),
            (ExistingKind::Incompatible, Action::RetireThenSpawn),
            "a same-build daemon of another protocol is retired as before"
        );
    }

    #[test]
    fn a_handshake_without_build_version_counts_as_older() {
        let without: DaemonHandshake = serde_json::from_value(serde_json::json!({
            "protocol_version": SUPPORTED[0],
            "port": 40123,
            "auth_token": "token",
            "pid": 7,
            "supported_versions": SUPPORTED,
        }))
        .expect("a handshake without build_version decodes");
        assert_eq!(without.build_version, "");
        assert_eq!(
            action_on(without),
            (ExistingKind::OlderBuild, Action::RetireThenSpawn)
        );
        assert_eq!(
            action_on(of_build("not-a-version", SUPPORTED)),
            (ExistingKind::OlderBuild, Action::RetireThenSpawn),
            "an unparsable build counts as older"
        );
    }

    #[test]
    fn a_listener_answering_health_without_a_proof_is_not_a_daemon() {
        let scratch = ScratchDir::new("classify-health");
        let fake = FakeListener::healthy();
        let file = handshake_naming(4242, fake.port, "token", SUPPORTED);
        write_daemon_json(&scratch.0, &file);

        let existing = block_on(classify_existing_daemon_in(
            &scratch.0,
            None,
            client(),
            HANG_GUARD,
        ));

        assert_eq!(existing.kind(), ExistingKind::Missing);
        assert!(!fake.saw_authorization(), "heads: {:?}", fake.heads());
    }

    #[test]
    fn a_proven_listener_is_classified_from_the_file_it_proved() {
        let scratch = ScratchDir::new("classify-proven");
        let fake = FakeListener::proving("good-token");

        let compatible = handshake_naming(4242, fake.port, "good-token", SUPPORTED);
        write_daemon_json(&scratch.0, &compatible);
        let existing = block_on(classify_existing_daemon_in(
            &scratch.0,
            None,
            client(),
            HANG_GUARD,
        ));
        assert_eq!(existing.kind(), ExistingKind::Compatible);
        assert_eq!(
            existing.handshake().map(|h| h.port),
            Some(fake.port),
            "classified from another file"
        );

        let incompatible = handshake_naming(4242, fake.port, "good-token", &[0]);
        write_daemon_json(&scratch.0, &incompatible);
        let existing = block_on(classify_existing_daemon_in(
            &scratch.0,
            None,
            client(),
            HANG_GUARD,
        ));
        assert_eq!(existing.kind(), ExistingKind::Incompatible);
    }

    /// The ordinary daemon `scratch`'s `daemon.json` names, of `build` and
    /// speaking `versions`, proven by `fake`, as an elevated caller judges it.
    fn elevated_step_on(
        scratch: &ScratchDir,
        fake: &FakeListener,
        build: &str,
        versions: &[u32],
    ) -> (ExistingKind, ElevatedStep) {
        elevated_step_as(scratch, fake, build, versions, Profile::Ordinary)
    }

    /// [`elevated_step_on`] for a daemon whose process runs as `daemon_profile`.
    fn elevated_step_as(
        scratch: &ScratchDir,
        fake: &FakeListener,
        build: &str,
        versions: &[u32],
        daemon_profile: Profile,
    ) -> (ExistingKind, ElevatedStep) {
        let file = DaemonHandshake {
            build_version: build.to_owned(),
            ..handshake_naming(4242, fake.port, "good-token", versions)
        };
        write_daemon_json(&scratch.0, &file);
        let existing = block_on(classify_existing_daemon_in(
            &scratch.0,
            None,
            client(),
            HANG_GUARD,
        ));
        (
            existing.kind(),
            elevated_step(&existing, SUPPORTED, daemon_profile),
        )
    }

    #[test]
    fn an_elevated_caller_retires_an_elevated_daemon_left_in_the_ordinary_profile() {
        let scratch = ScratchDir::new("elevated-left-behind");
        let fake = FakeListener::proving("good-token");
        for build in [CLIENT_BUILD, "0.0.1", "999.0.0"] {
            for versions in [SUPPORTED, &[0][..]] {
                let (_, step) =
                    elevated_step_as(&scratch, &fake, build, versions, Profile::Elevated);
                assert_eq!(
                    step,
                    ElevatedStep::RetireThenUseElevatedProfile,
                    "an elevated daemon of build {build} speaking {versions:?}"
                );
            }
        }
    }

    #[test]
    fn an_unreadable_daemon_integrity_counts_as_ordinary() {
        let unread = ordinary_daemon_profile(4242, Err(anyhow::anyhow!("access is denied")));
        assert_eq!(unread, Profile::Ordinary);
        assert_eq!(
            ordinary_daemon_profile(4242, Ok(Profile::Elevated)),
            Profile::Elevated
        );
        assert_eq!(
            ordinary_daemon_profile(4242, Ok(Profile::Ordinary)),
            Profile::Ordinary
        );
        // With its integrity unread, the daemon gets the ordinary rule: reused
        // or refused, never retired.
        assert_eq!(
            elevated_caller_action(ExistingKind::OlderBuild, true, unread),
            ElevatedStep::Reuse
        );
        assert_eq!(
            elevated_caller_action(ExistingKind::Incompatible, false, unread),
            ElevatedStep::Refuse(OrdinaryDaemonIncompatible)
        );
    }

    #[test]
    fn an_elevated_caller_reuses_a_running_ordinary_daemon_of_any_build() {
        let scratch = ScratchDir::new("elevated-reuse");
        let fake = FakeListener::proving("good-token");
        for (build, kind) in [
            (CLIENT_BUILD, ExistingKind::Compatible),
            ("0.0.1", ExistingKind::OlderBuild),
            ("999.0.0", ExistingKind::NewerBuild),
        ] {
            assert_eq!(
                elevated_step_on(&scratch, &fake, build, SUPPORTED),
                (kind, ElevatedStep::Reuse),
                "an ordinary daemon of build {build}"
            );
        }
        assert_eq!(
            elevated_caller_action(ExistingKind::StaleBinary, true, Profile::Ordinary),
            ElevatedStep::Reuse
        );
    }

    #[test]
    fn an_elevated_caller_refuses_an_ordinary_daemon_it_cannot_talk_to() {
        let scratch = ScratchDir::new("elevated-refuse");
        let fake = FakeListener::proving("good-token");
        for (build, kind) in [
            (CLIENT_BUILD, ExistingKind::Incompatible),
            ("0.0.1", ExistingKind::OlderBuild),
            ("999.0.0", ExistingKind::NewerBuild),
        ] {
            assert_eq!(
                elevated_step_on(&scratch, &fake, build, &[0]),
                (kind, ElevatedStep::Refuse(OrdinaryDaemonIncompatible)),
                "an ordinary daemon of build {build} speaking none of the client's versions"
            );
        }
        assert_eq!(
            OrdinaryDaemonIncompatible.to_string(),
            "an ordinary rustling-tulip daemon is running that this app cannot talk to; stop it \
             from an ordinary terminal with \"rustling-tulipd shutdown\", then start this app again"
        );
    }

    #[test]
    fn an_elevated_caller_goes_to_its_own_profile_when_no_ordinary_daemon_runs() {
        let empty = ScratchDir::new("elevated-none");
        let existing = block_on(classify_existing_daemon_in(
            &empty.0,
            None,
            client(),
            HANG_GUARD,
        ));
        assert_eq!(existing.kind(), ExistingKind::Missing);
        assert_eq!(
            elevated_step(&existing, SUPPORTED, Profile::Ordinary),
            ElevatedStep::UseElevatedProfile
        );

        let stale = ScratchDir::new("elevated-stale");
        let fake = FakeListener::healthy();
        write_daemon_json(
            &stale.0,
            &handshake_naming(4242, fake.port, "stale-token", SUPPORTED),
        );
        let existing = block_on(classify_existing_daemon_in(
            &stale.0,
            None,
            client(),
            HANG_GUARD,
        ));
        assert_eq!(existing.kind(), ExistingKind::Missing);
        assert_eq!(
            elevated_step(&existing, SUPPORTED, Profile::Ordinary),
            ElevatedStep::UseElevatedProfile,
            "a file naming no live daemon is no ordinary daemon"
        );

        assert_eq!(
            elevated_caller_action(ExistingKind::ElevatedUnreadable, false, Profile::Ordinary),
            ElevatedStep::UseElevatedProfile
        );
    }

    #[test]
    fn an_ordinary_caller_never_probes_the_elevated_profile() {
        assert_eq!(profiles_to_probe(Profile::Ordinary), &[Profile::Ordinary]);
        let scratch = ScratchDir::new("ordinary-probe");
        let probed = roots_to_probe_in(
            Profile::Ordinary,
            &Overrides::default(),
            &scratch.0.join("config"),
            &scratch.0,
        );
        assert_eq!(probed.len(), 1, "{probed:?}");
        assert_eq!(probed[0].0, Profile::Ordinary);
        assert_eq!(probed[0].1.root, None);
        assert_eq!(probed[0].1.config, scratch.0.join("config"));
    }

    #[test]
    fn wait_for_handshake_skips_a_stale_file_whose_port_answers_health() {
        let scratch = ScratchDir::new("wait-stale");
        let (stale, polled) = FakeListener::healthy_signalling();
        let daemon = FakeListener::proving("good-token");
        write_daemon_json(
            &scratch.0,
            &handshake_naming(4242, stale.port, "stale-token", SUPPORTED),
        );

        let dir = scratch.0.clone();
        let waiter = std::thread::spawn(move || {
            block_on(wait_for_handshake_in(
                &dir,
                SUPPORTED,
                HANG_GUARD,
                HANG_GUARD,
                crate::read_handshake_file,
                None,
            ))
        });
        polled
            .recv_timeout(HANG_GUARD)
            .expect("hung: the wait never challenged the stale file's port");
        let good = handshake_naming(4343, daemon.port, "good-token", SUPPORTED);
        let staged = scratch.0.join("daemon.json.tmp");
        std::fs::write(
            &staged,
            serde_json::to_vec(&good).expect("encode handshake"),
        )
        .expect("write the staged daemon.json");
        std::fs::rename(&staged, crate::handshake_file_in(&scratch.0))
            .expect("rename the good daemon.json in");

        let found = waiter
            .join()
            .expect("the waiting thread")
            .expect("the wait accepts the proven file");
        assert_eq!(found.port, daemon.port);
        assert_eq!(found.auth_token, "good-token");
    }

    #[test]
    fn the_public_handshake_wait_says_whether_a_daemon_answered() {
        let scratch = ScratchDir::new("public-handshake-wait");
        let none = block_on(super::wait_for_daemon_handshake(
            &scratch.0,
            Duration::from_millis(300),
        ));
        assert!(
            matches!(none, super::HandshakeWait::NoAnswer),
            "no daemon.json: nothing answered, got {none:?}"
        );
        let daemon = FakeListener::proving("good-token");
        write_daemon_json(
            &scratch.0,
            &handshake_naming(4343, daemon.port, "good-token", SUPPORTED),
        );
        let answered = block_on(super::wait_for_daemon_handshake(&scratch.0, HANG_GUARD));
        assert!(
            matches!(&answered, super::HandshakeWait::Answered(found) if found.pid == 4343),
            "the proven daemon answered, got {answered:?}"
        );
    }

    #[test]
    fn the_public_handshake_wait_accepts_a_daemon_of_another_protocol() {
        let scratch = ScratchDir::new("public-handshake-wait-other-protocol");
        let daemon = FakeListener::proving("good-token");
        let disjoint = [SUPPORTED.iter().max().copied().unwrap_or(0) + 100];
        write_daemon_json(
            &scratch.0,
            &handshake_naming(4343, daemon.port, "good-token", &disjoint),
        );
        let answered = block_on(super::wait_for_daemon_handshake(&scratch.0, HANG_GUARD));
        assert!(
            matches!(&answered, super::HandshakeWait::Answered(found) if found.supported() == disjoint),
            "a proven daemon of another protocol answered, got {answered:?}"
        );
    }

    /// A daemon that failed before it could write `daemon.json` reports the
    /// error through its start-failure file, which ends the wait at once.
    #[test]
    fn a_start_failure_file_ends_the_wait_with_its_text() {
        let scratch = ScratchDir::new("wait-start-failure");
        let failure = scratch
            .0
            .join("logs")
            .join(format!("{START_FAILURE_FILE}-1-0.txt"));
        std::fs::create_dir_all(
            failure
                .parent()
                .expect("the failure file has a parent folder"),
        )
        .expect("create the logs folder");
        std::fs::write(&failure, r"protected root C:\x is unsafe").expect("write the failure file");

        let err = block_on(wait_for_handshake_in(
            &scratch.0,
            SUPPORTED,
            Duration::from_secs(30),
            HANG_GUARD,
            crate::read_handshake_file,
            Some(&failure),
        ))
        .expect_err("the failure file ends the wait");

        assert!(
            format!("{err:#}").contains(r"protected root C:\x is unsafe"),
            "the wait returns the daemon's own error, not a timeout: {err:#}"
        );
    }

    /// A failure file holding only whitespace reports no failure, so the wait
    /// still ends on the generic timeout.
    #[test]
    fn a_blank_start_failure_file_is_ignored() {
        let scratch = ScratchDir::new("wait-start-failure-blank");
        let failure = scratch
            .0
            .join("logs")
            .join(format!("{START_FAILURE_FILE}-1-0.txt"));
        std::fs::create_dir_all(
            failure
                .parent()
                .expect("the failure file has a parent folder"),
        )
        .expect("create the logs folder");
        std::fs::write(&failure, " \r\n\t").expect("write the failure file");

        let err = block_on(wait_for_handshake_in(
            &scratch.0,
            SUPPORTED,
            Duration::from_millis(300),
            HANG_GUARD,
            crate::read_handshake_file,
            Some(&failure),
        ))
        .expect_err("no daemon appears");

        assert_eq!(
            format!("{err:#}"),
            "daemon failed to start within the timeout"
        );
    }

    #[test]
    fn daemon_start_args_name_the_failure_file() {
        let args = daemon_start_args(Path::new(r"C:\cfg\logs\daemon-start-failure-4242-0.txt"));

        assert_eq!(
            args,
            vec![
                std::ffi::OsString::from("--start-failure-file"),
                std::ffi::OsString::from(r"C:\cfg\logs\daemon-start-failure-4242-0.txt"),
            ]
        );
    }

    /// A terminal sends Ctrl-C and a hang-up to its foreground process group,
    /// so a daemon sharing the caller's group would take the client's signal
    /// with it. Its group is its own, named by its pid.
    #[cfg(unix)]
    #[test]
    fn daemon_command_starts_its_own_process_group() {
        let scratch = ScratchDir::new("daemon-process-group");
        let mut child = daemon_command(
            Path::new("/bin/sleep"),
            &[std::ffi::OsString::from("30")],
            &scratch.0,
        )
        .spawn()
        .expect("spawn the stand-in daemon");
        let pid = child.id();
        let ps = std::process::Command::new("ps")
            .args(["-o", "pgid=", "-p", &pid.to_string()])
            .output()
            .expect("read the stand-in's process group");
        assert!(
            ps.status.success(),
            "ps failed reading the group of {pid}: {}",
            String::from_utf8_lossy(&ps.stderr)
        );
        let pgid: u32 = String::from_utf8_lossy(&ps.stdout)
            .trim()
            .parse()
            .expect("ps prints the process group as a number");
        child.kill().expect("kill the stand-in daemon");
        child.wait().expect("reap the stand-in daemon");

        assert_eq!(
            pgid, pid,
            "the daemon shares the process group of whoever started it"
        );
    }

    /// Join the test process to a fresh job with `flags` and return the job.
    ///
    /// A process stays in a job for good, so each test that calls this needs a
    /// test process of its own: nextest runs every test in its own process
    /// (under `cargo test` they would share one, and the counts would mix).
    /// The test process may already sit in a job (the terminal's, the gate's);
    /// jobs nest on Windows 8 and later, so joining another one still works.
    #[cfg(windows)]
    fn join_new_job(flags: JOB_OBJECT_LIMIT) -> HANDLE {
        let job = new_job(flags);
        // SAFETY: `job` is a live job handle and GetCurrentProcess returns a pseudo handle.
        unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) }.expect(
            "join the test process to a new job; jobs nest only on Windows 8 and later, \
             so this test cannot prove anything without one",
        );
        job
    }

    /// A fresh job with the extended limit `flags`.
    #[cfg(windows)]
    fn new_job(flags: JOB_OBJECT_LIMIT) -> HANDLE {
        // SAFETY: no security attributes and no name; the handle lives as long as the test process.
        let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.expect("create a job object");
        // The breakaway flags are extended limits, which the basic class refuses.
        let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: flags,
                ..Default::default()
            },
            ..Default::default()
        };
        let len = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
            .expect("the limit struct's size fits in u32");
        // SAFETY: `limits` is a live JOBOBJECT_EXTENDED_LIMIT_INFORMATION and `len` is its size.
        unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                len,
            )
        }
        .expect("set the job's limit flags");
        job
    }

    /// How many processes have ever been in `job`, the exited ones included.
    #[cfg(windows)]
    fn processes_ever_in(job: HANDLE) -> u32 {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let len = u32::try_from(size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>())
            .expect("the accounting struct's size fits in u32");
        // SAFETY: `info` is a live JOBOBJECT_BASIC_ACCOUNTING_INFORMATION and `len` is its size.
        unsafe {
            QueryInformationJobObject(
                Some(job),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                len,
                None,
            )
        }
        .expect("read the job's accounting");
        info.TotalProcesses
    }

    /// `%SystemRoot%\System32\cmd.exe`: the daemon spawn runs the path it is
    /// given and searches no PATH.
    #[cfg(windows)]
    fn system_cmd() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot is set"))
            .join("System32")
            .join("cmd.exe")
    }

    /// The daemon spawn hands the daemon the NUL device as its std handles,
    /// and that one handle is the whole list it lets the daemon inherit.
    #[cfg(windows)]
    #[test]
    fn the_daemon_spawn_hands_over_only_the_nul_handle() {
        let child_std = crate::spawn_detached::ChildStd::open(super::DAEMON_STD_HANDLES)
            .expect("open the daemon's std handles");
        let inherited = child_std.inherited();
        assert_eq!(
            inherited.len(),
            1,
            "the handle list holds the NUL handle and nothing else: {inherited:?}"
        );
        assert!(
            inherited.iter().all(|handle| !handle.is_invalid()),
            "the one inherited handle is an open NUL handle: {inherited:?}"
        );
    }

    /// `cmd.exe` stands in for the daemon: with a null stdin it reads EOF and exits.
    #[cfg(windows)]
    fn spawn_stand_in_daemon() -> anyhow::Result<()> {
        block_on(spawn_daemon(
            &system_cmd(),
            Path::new("unused-templates"),
            Path::new("unused-start-failure"),
        ))
    }

    #[cfg(windows)]
    #[test]
    fn spawned_daemon_leaves_a_job_that_allows_breakaway() {
        let job = join_new_job(JOB_OBJECT_LIMIT_BREAKAWAY_OK);

        spawn_stand_in_daemon().expect("spawn the stand-in daemon");

        assert_eq!(
            processes_ever_in(job),
            1,
            "the daemon joined the caller's job instead of breaking away"
        );
    }

    #[cfg(windows)]
    #[test]
    fn spawned_daemon_escapes_a_job_that_forbids_breakaway() {
        let job = join_new_job(JOB_OBJECT_LIMIT(0));

        spawn_stand_in_daemon().expect("spawn the stand-in daemon outside the job");

        assert_eq!(
            processes_ever_in(job),
            1,
            "the daemon started inside the caller's job instead of escaping it"
        );
    }

    #[cfg(windows)]
    #[test]
    fn plain_spawn_when_the_wmi_launch_fails() {
        let job = join_new_job(JOB_OBJECT_LIMIT(0));

        block_on(spawn_daemon_with(
            &system_cmd(),
            &[],
            Path::new("unused-templates"),
            |_, _, _| Err(anyhow::anyhow!("injected WMI launch failure")),
        ))
        .expect("spawn the stand-in daemon inside the job");

        assert_eq!(
            processes_ever_in(job),
            2,
            "the daemon should have started inside the caller's job"
        );
    }

    /// One end of a pipe, moved to the thread that reads it.
    #[cfg(windows)]
    struct PipeEnd(HANDLE);

    // SAFETY: a pipe handle is a kernel handle, valid from any thread of this
    // process; the reading thread is its only user and closes it once.
    #[cfg(windows)]
    unsafe impl Send for PipeEnd {}

    /// A started daemon holds no handle of its caller's: with an inheritable
    /// pipe open (neither end a std handle), closing our write end breaks the
    /// pipe at once, which it cannot while the daemon holds a copy of it.
    #[cfg(windows)]
    #[test]
    fn spawned_daemon_inherits_no_caller_handle() {
        use windows::Win32::Foundation::ERROR_BROKEN_PIPE;
        use windows::Win32::Security::SECURITY_ATTRIBUTES;
        use windows::Win32::Storage::FileSystem::ReadFile;
        use windows::Win32::System::Pipes::CreatePipe;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const READ_HANG_GUARD: Duration = Duration::from_secs(10);

        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(std::mem::size_of::<SECURITY_ATTRIBUTES>())
                .expect("the attributes' size fits a u32"),
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: true.into(),
        };
        let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
        // SAFETY: creates an anonymous pipe into two handles this test owns.
        unsafe {
            CreatePipe(
                &raw mut read,
                &raw mut write,
                Some(&raw const attributes),
                0,
            )
        }
        .expect("create an inheritable pipe");
        let args: Vec<OsString> = ["-n", "600", "127.0.0.1"]
            .into_iter()
            .map(OsString::from)
            .collect();
        let spawned = spawn_daemon_with_flags(
            Path::new(r"C:\Windows\System32\PING.EXE"),
            &args,
            Path::new("unused-templates"),
            CREATE_NO_WINDOW | DETACHED_PROCESS,
        );
        let _stand_in = KillOnDrop(spawned.expect("spawn the stand-in daemon").pid());
        // SAFETY: closes our write end, once; the read end stays open below.
        unsafe { CloseHandle(write) }.expect("close our write end");

        let (done_tx, done) = std::sync::mpsc::channel();
        let read_end = PipeEnd(read);
        std::thread::spawn(move || {
            let read_end = read_end;
            let mut buffer = [0u8; 16];
            let mut got = 0u32;
            // SAFETY: reads into a live buffer from a pipe handle this thread
            // owns; `got` is a live u32.
            let result =
                unsafe { ReadFile(read_end.0, Some(&mut buffer), Some(&raw mut got), None) };
            // SAFETY: closes the read end this thread owns, once.
            let _ = unsafe { CloseHandle(read_end.0) };
            let _ = done_tx.send(result.map(|()| got));
        });
        let result = done
            .recv_timeout(READ_HANG_GUARD)
            .expect("hung: the read end stayed open, so the stand-in daemon holds the write end");
        let code = result.err().map(|err| err.code());
        assert_eq!(
            code,
            Some(ERROR_BROKEN_PIPE.to_hresult()),
            "the read ends in a broken pipe once our write end closes"
        );
    }

    /// Set on the re-executed child of the kill-on-close test, to the path of
    /// the file it writes the stand-in daemon's pid to.
    #[cfg(windows)]
    const KILL_ON_CLOSE_CHILD_ENV: &str = "RT_TEST_KILL_ON_CLOSE_CHILD_PID_FILE";
    /// Only a hang guard, generous because a WMI launch is slow on a busy machine.
    #[cfg(windows)]
    const LAUNCH_HANG_GUARD: Duration = Duration::from_secs(120);

    /// The daemon must survive the job it was started from. Closing a job the
    /// test process sits in would kill the test, so the test binary re-runs
    /// itself as a child inside a kill-on-close job that forbids breakaway,
    /// the child starts the stand-in daemon, and the parent closes the job.
    #[cfg(windows)]
    #[test]
    fn daemon_survives_closing_a_kill_on_close_job_that_forbids_breakaway() {
        if let Some(pid_file) = std::env::var_os(KILL_ON_CLOSE_CHILD_ENV) {
            spawn_long_lived_stand_in(Path::new(&pid_file));
            return;
        }
        let scratch = ScratchDir::new("kill-on-close");
        let pid_file = scratch.0.join("stand-in.pid");
        let job = new_job(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE);
        let mut child = std::process::Command::new(
            std::env::current_exe().expect("the test binary's path"),
        )
        .args([
            "--exact",
            "supervisor::tests::daemon_survives_closing_a_kill_on_close_job_that_forbids_breakaway",
            "--nocapture",
        ])
        .env(KILL_ON_CLOSE_CHILD_ENV, &pid_file)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("re-run the test binary as the job's child");
        // SAFETY: `job` is live, and the child's handle lives as long as `child`.
        unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) }
            .expect("put the child in the kill-on-close job");
        child
            .stdin
            .take()
            .expect("the child's stdin")
            .write_all(b"go\n")
            .expect("tell the child to start the stand-in");

        let stand_in = KillOnDrop(wait_for_pid_file(&pid_file, &mut child));
        assert!(
            !is_in_job(stand_in.0, job),
            "the daemon started inside the caller's kill-on-close job"
        );
        // SAFETY: `job` is our only handle to the job, closed once, here.
        unsafe { CloseHandle(job) }.expect("close the kill-on-close job");
        child.wait().expect("wait for the job's child to end");

        assert!(
            is_running(stand_in.0),
            "the daemon died with the caller's job"
        );
    }

    /// The re-executed child: waits for the parent's go line (sent once the
    /// child is in the job), starts a long-lived stand-in daemon and writes its
    /// pid to `pid_file`.
    #[cfg(windows)]
    fn spawn_long_lived_stand_in(pid_file: &Path) {
        let mut go = String::new();
        std::io::stdin()
            .read_line(&mut go)
            .expect("read the parent's go line");
        if go.trim_end() != "go" {
            // EOF or anything else: the parent never put this child in its job.
            return;
        }
        let args: Vec<OsString> = ["-n", "600", "127.0.0.1"]
            .into_iter()
            .map(OsString::from)
            .collect();
        let pid = block_on(spawn_daemon_with(
            Path::new(r"C:\Windows\System32\PING.EXE"),
            &args,
            Path::new("unused-templates"),
            crate::wmi_launch::launch,
        ))
        .expect("spawn the long-lived stand-in daemon");
        let staged = pid_file.with_extension("tmp");
        std::fs::write(&staged, pid.to_string()).expect("write the stand-in's pid");
        std::fs::rename(&staged, pid_file).expect("move the stand-in's pid file in place");
    }

    /// The pid the child wrote to `pid_file`, failing as hung after
    /// [`LAUNCH_HANG_GUARD`] and at once when the child ends without writing it.
    #[cfg(windows)]
    fn wait_for_pid_file(pid_file: &Path, child: &mut std::process::Child) -> u32 {
        let deadline = Instant::now() + LAUNCH_HANG_GUARD;
        while !pid_file.exists() {
            if let Some(status) = child.try_wait().expect("poll the job's child") {
                if pid_file.exists() {
                    break;
                }
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    pipe.read_to_string(&mut stderr)
                        .expect("read the child's stderr");
                }
                assert!(
                    status.success(),
                    "the job's child failed ({status}): {stderr}"
                );
                assert!(
                    pid_file.exists(),
                    "the job's child ended without writing the pid: {stderr}"
                );
            }
            assert!(
                Instant::now() < deadline,
                "hung: the job's child wrote no stand-in pid"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        std::fs::read_to_string(pid_file)
            .expect("read the stand-in's pid")
            .trim()
            .parse()
            .expect("the pid file holds a pid")
    }

    /// Whether the process `pid` is in `job`.
    #[cfg(windows)]
    fn is_in_job(pid: u32, job: HANDLE) -> bool {
        // SAFETY: no pointer arguments; the handle is closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .expect("open the stand-in daemon");
        let mut inside = BOOL::default();
        // SAFETY: both handles are live and `inside` is a live BOOL.
        let checked = unsafe { IsProcessInJob(process, Some(job), &raw mut inside) };
        // SAFETY: `process` was opened above and is closed once, here.
        unsafe { CloseHandle(process) }.expect("close the stand-in's handle");
        checked.expect("ask whether the stand-in is in the job");
        inside.as_bool()
    }

    /// Whether the process `pid` is still running.
    #[cfg(windows)]
    fn is_running(pid: u32) -> bool {
        // SAFETY: no pointer arguments; the handle is closed below.
        let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return false;
        };
        let mut code = 0;
        // SAFETY: `process` is live and `code` is a live u32.
        let read = unsafe { GetExitCodeProcess(process, &raw mut code) };
        // SAFETY: `process` was opened above and is closed once, here.
        unsafe { CloseHandle(process) }.expect("close the stand-in's handle");
        read.expect("read the stand-in's exit code");
        code == STILL_ACTIVE.0.cast_unsigned()
    }

    /// Terminates the process with this pid on drop, so a test leaves no
    /// stand-in daemon behind.
    #[cfg(windows)]
    struct KillOnDrop(u32);

    #[cfg(windows)]
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            // SAFETY: no pointer arguments; the returned handle is closed below.
            let handle = match unsafe { OpenProcess(PROCESS_TERMINATE, false, self.0) } {
                Ok(handle) => handle,
                Err(err) => {
                    warn!(
                        ?err,
                        pid = self.0,
                        "cannot open the stand-in daemon to end it"
                    );
                    return;
                }
            };
            // SAFETY: `handle` was opened above with PROCESS_TERMINATE.
            if let Err(err) = unsafe { TerminateProcess(handle, 1) } {
                warn!(?err, pid = self.0, "cannot end the stand-in daemon");
            }
            // SAFETY: `handle` was opened above and is closed once, here.
            if let Err(err) = unsafe { CloseHandle(handle) } {
                warn!(
                    ?err,
                    pid = self.0,
                    "cannot close the stand-in daemon's handle"
                );
            }
        }
    }

    #[test]
    fn retire_never_kills_a_pid_no_proof_vouched_for() {
        let scratch = ScratchDir::new("retire-unproven");
        let fake = FakeListener::healthy();
        let mut child = stand_in();
        let file = handshake_naming(child.id(), fake.port, "token", &[0]);
        write_daemon_json(&scratch.0, &file);

        let retired = block_on(retire_daemon_in(
            &scratch.0,
            &file,
            HANG_GUARD,
            HANG_GUARD,
            &listener_owner::listener_owner,
        ));
        let alive = child.try_wait().expect("poll the stand-in").is_none();
        let _ = child.kill();
        let _ = child.wait();

        let err = retired.expect_err("an unproven listener is not reported as retired");
        assert_eq!(format!("{err:#}"), stopped_proving(fake.port));
        assert!(alive, "the stand-in was killed");
        assert!(!fake.saw_authorization(), "heads: {:?}", fake.heads());
    }

    fn stopped_proving(port: u16) -> String {
        format!(
            "the daemon on 127.0.0.1:{port} stopped proving it holds its token while being \
             retired; not replacing it"
        )
    }

    #[test]
    fn retire_does_not_report_success_when_the_daemon_stops_proving() {
        let scratch = ScratchDir::new("retire-silent");
        let fake = FakeListener::silent();
        let mut child = stand_in();
        let file = handshake_naming(child.id(), fake.port, "token", &[0]);
        write_daemon_json(&scratch.0, &file);

        // The silent listener never answers, so a short proof budget only
        // decides how soon the retire gives up waiting for nothing.
        let retired = block_on(retire_daemon_in(
            &scratch.0,
            &file,
            Duration::from_millis(200),
            HANG_GUARD,
            &listener_owner::listener_owner,
        ));
        let alive = child.try_wait().expect("poll the stand-in").is_none();
        let _ = child.kill();
        let _ = child.wait();

        let err = retired.expect_err("a daemon that stopped proving is not reported as retired");
        assert_eq!(format!("{err:#}"), stopped_proving(fake.port));
        assert!(alive, "the stand-in was killed");
        assert!(!fake.saw_authorization(), "heads: {:?}", fake.heads());
    }

    #[test]
    fn retire_shuts_down_a_proven_daemon_through_its_pinned_pid() {
        let scratch = ScratchDir::new("retire-proven");
        let fake = FakeListener::proving("good-token");
        let mut child = stand_in();
        let pid = child.id();
        let file = handshake_naming(pid, fake.port, "good-token", &[0]);
        write_daemon_json(&scratch.0, &file);

        // The stand-in ignores `/shutdown`, so the graceful wait always runs
        // out and the force-stop is what ends it. The fake listener lives in
        // this test process, so the stand-in is named as its owner.
        let retired = block_on(retire_daemon_in(
            &scratch.0,
            &file,
            HANG_GUARD,
            Duration::from_millis(300),
            &move |_| Ok(Some(pid)),
        ));
        if retired.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().expect("wait for the stand-in");

        retired.expect("retiring a proven daemon succeeds");
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt as _;

            assert_eq!(
                status.signal(),
                Some(15),
                "the stand-in was not sent SIGTERM: {status}"
            );
        }
        assert!(
            fake.heads()
                .iter()
                .any(|head| head.starts_with("POST /shutdown ")
                    && head.contains("\r\nAuthorization: Bearer good-token\r\n")),
            "no bearer shutdown reached the proven daemon: {:?}",
            fake.heads()
        );
        assert!(
            !status.success(),
            "the stand-in exited on its own: {status}"
        );
        assert!(
            !crate::handshake_file_in(&scratch.0).exists(),
            "daemon.json survived"
        );
    }

    #[test]
    fn retire_falls_back_to_the_shutdown_request_when_the_pid_does_not_own_the_listener() {
        let scratch = ScratchDir::new("retire-stub-not-owner");
        let fake = FakeListener::proving("good-token");
        let mut child = stand_in();
        let file = handshake_naming(child.id(), fake.port, "good-token", &[0]);
        write_daemon_json(&scratch.0, &file);

        // The proving listener lives in this test process, so this process,
        // not the stand-in, is named as its owner.
        let retired = block_on(retire_daemon_in(
            &scratch.0,
            &file,
            HANG_GUARD,
            Duration::from_millis(300),
            &|_| Ok(Some(std::process::id())),
        ));
        let alive = child.try_wait().expect("poll the stand-in").is_none();
        let _ = child.kill();
        let _ = child.wait();

        let err = retired.expect_err("a daemon that would not stop is not reported as retired");
        assert_eq!(
            format!("{err:#}"),
            format!(
                "the daemon (pid {}) did not stop after a shutdown request, and its pid does not \
                 own the proven listener on 127.0.0.1:{}, so it was not force-stopped",
                file.pid, fake.port
            )
        );
        assert!(alive, "the stand-in was killed");
        assert!(
            fake.heads()
                .iter()
                .any(|head| head.starts_with("POST /shutdown ")
                    && head.contains("\r\nAuthorization: Bearer good-token\r\n")),
            "no bearer shutdown reached the proven daemon: {:?}",
            fake.heads()
        );
    }

    #[test]
    fn retire_falls_back_to_the_shutdown_request_when_the_owner_cannot_be_read() {
        let scratch = ScratchDir::new("retire-stub-owner-unreadable");
        let fake = FakeListener::proving("good-token");
        let mut child = stand_in();
        let file = handshake_naming(child.id(), fake.port, "good-token", &[0]);
        write_daemon_json(&scratch.0, &file);

        let retired = block_on(retire_daemon_in(
            &scratch.0,
            &file,
            HANG_GUARD,
            Duration::from_millis(300),
            &|_| Err(anyhow::anyhow!("lsof failed")),
        ));
        let alive = child.try_wait().expect("poll the stand-in").is_none();
        let _ = child.kill();
        let _ = child.wait();

        let err = retired.expect_err("a daemon that would not stop is not reported as retired");
        assert_eq!(
            format!("{err:#}"),
            format!(
                "the daemon (pid {}) did not stop after a shutdown request, and its pid does not \
                 own the proven listener on 127.0.0.1:{}, so it was not force-stopped",
                file.pid, fake.port
            )
        );
        assert!(alive, "the stand-in was killed");
        assert!(
            fake.heads()
                .iter()
                .any(|head| head.starts_with("POST /shutdown ")
                    && head.contains("\r\nAuthorization: Bearer good-token\r\n")),
            "no bearer shutdown reached the proven daemon: {:?}",
            fake.heads()
        );
    }

    #[cfg(windows)]
    #[test]
    fn retire_does_not_force_stop_a_pid_that_does_not_own_the_proven_listener() {
        let scratch = ScratchDir::new("retire-not-owner");
        let fake = FakeListener::proving("good-token");
        let mut child = stand_in();
        let file = handshake_naming(child.id(), fake.port, "good-token", &[0]);
        write_daemon_json(&scratch.0, &file);

        // The proving listener lives in this test process, so the real lookup
        // names this process, not the stand-in, as the listener's owner.
        let retired = block_on(retire_daemon_in(
            &scratch.0,
            &file,
            HANG_GUARD,
            Duration::from_millis(300),
            &listener_owner::listener_owner,
        ));
        let alive = child.try_wait().expect("poll the stand-in").is_none();
        let _ = child.kill();
        let _ = child.wait();

        let err = retired.expect_err("a daemon that would not stop is not reported as retired");
        assert_eq!(
            format!("{err:#}"),
            format!(
                "the daemon (pid {}) did not stop after a shutdown request, and its pid does not \
                 own the proven listener on 127.0.0.1:{}, so it was not force-stopped",
                file.pid, fake.port
            )
        );
        assert!(alive, "the stand-in was killed");
        assert!(
            fake.heads()
                .iter()
                .any(|head| head.starts_with("POST /shutdown ")
                    && head.contains("\r\nAuthorization: Bearer good-token\r\n")),
            "no bearer shutdown reached the proven daemon: {:?}",
            fake.heads()
        );
    }

    #[test]
    fn matches_template_names() {
        assert!(is_daemon_image("rustling-tulipd.exe"));
        assert!(is_daemon_image("rustling-tulipd"));
        assert!(is_daemon_image("Rustling-TulipD.EXE"));
    }

    #[test]
    fn matches_cached_hashed_names() {
        assert!(is_daemon_image("rustling-tulipd-aaaaaaaaaaaaaaaa.exe"));
        assert!(is_daemon_image("rustling-tulipd-0123456789abcdef"));
    }

    #[test]
    fn rejects_unrelated_names() {
        assert!(!is_daemon_image("rustling-tulipdfoo.exe"));
        assert!(!is_daemon_image("rustling-tulip.exe")); // GUI app, not daemon
        assert!(!is_daemon_image("rt-tracer.exe"));
        assert!(!is_daemon_image(""));
    }

    #[cfg(windows)]
    #[test]
    fn path_scope_matches_only_cache_children() {
        let root = Path::new(r"C:\rt\.tmp\e2e\binaries");
        assert!(path_is_under(
            Path::new(r"C:\rt\.tmp\e2e\binaries\rustling-tulipd-hash.exe"),
            root,
        ));
        assert!(!path_is_under(
            Path::new(r"C:\rt\.tmp\e2e\binaries-other\rustling-tulipd-hash.exe"),
            root,
        ));
    }

    #[cfg(windows)]
    #[test]
    fn daemon_exe_match_normalizes_windows_process_paths() {
        assert!(daemon_exe_matches_expected(
            Path::new(r"\\?\C:\rt\binaries\rustling-tulipd-aaaaaaaaaaaaaaaa.exe"),
            Path::new(r"C:\rt\binaries\rustling-tulipd-aaaaaaaaaaaaaaaa.exe"),
        ));
    }

    #[cfg(windows)]
    #[test]
    fn daemon_exe_match_rejects_stale_cached_daemon() {
        assert!(!daemon_exe_matches_expected(
            Path::new(r"C:\rt\binaries\rustling-tulipd-aaaaaaaaaaaaaaaa.exe"),
            Path::new(r"C:\rt\binaries\rustling-tulipd-bbbbbbbbbbbbbbbb.exe"),
        ));
    }

    #[cfg(not(windows))]
    #[test]
    fn path_scope_matches_only_cache_children() {
        let root = Path::new("/tmp/rt/.tmp/e2e/binaries");
        assert!(path_is_under(
            Path::new("/tmp/rt/.tmp/e2e/binaries/rustling-tulipd-hash"),
            root,
        ));
        assert!(!path_is_under(
            Path::new("/tmp/rt/.tmp/e2e/binaries-other/rustling-tulipd-hash"),
            root,
        ));
    }

    #[cfg(not(windows))]
    #[test]
    fn daemon_exe_match_rejects_stale_cached_daemon() {
        assert!(!daemon_exe_matches_expected(
            Path::new("/tmp/rt/binaries/rustling-tulipd-aaaaaaaaaaaaaaaa"),
            Path::new("/tmp/rt/binaries/rustling-tulipd-bbbbbbbbbbbbbbbb"),
        ));
    }
}
