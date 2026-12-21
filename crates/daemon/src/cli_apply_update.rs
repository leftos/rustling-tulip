//! The daemon's `apply-update` subcommand: put a staged release in place.
//!
//! The installer extracts everything it ships into `<install>\.staging` and
//! runs the staged daemon as `rustling-tulipd apply-update --from <staging>
//! --to <install> [--old-version <v>] [--update] [--relaunch] [--restart-daemon]`. This takes the
//! update lock, waits for the client to exit, refuses before stopping anything
//! while any exe but the daemon's still runs from the install folder, stops the
//! running daemon before anything is written, waits for bridges to leave,
//! refuses while anything still runs from the install folder, swaps each file
//! in through `<name>.new` and `<name>.old` (the client last, every swap
//! rolled back on a failure), removes the folders [`RETIRED_DIRS`] names, and
//! records the outcome in `last-result.json` (and, under
//! `--restart-daemon`, in `host-update-result.json` for the daemon too). A
//! wait that gives up says which process stayed.
//!
//! Once it tried the stop, it starts the installed daemon when the stop stopped
//! one, when the stop failed, or under `--restart-daemon`, and waits for its
//! handshake, so a client started next reuses that daemon instead of starting
//! its own. Then it starts the client when asked and none runs from the
//! install folder.
//!
//! When `--to` is an `.app` bundle the bundle replaces those files: the
//! installed app is renamed to `<name>.app.old`, the staged app is renamed into
//! its place, and a failure puts the old app back, so the signature seal is
//! never broken half-way.
//!
//! Like `shutdown`, it starts no tracing, takes no instance lock, rotates no log
//! and creates no folder but the one the result file lives in.

use anyhow::Context as _;
use daemon_client::{HandshakeWait, ProcessList, RunningExe, SystemProcesses};
use protocol::DaemonHandshake;
use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

/// The client's file name in the install folder; it is swapped in last and is
/// what `--relaunch` starts.
#[cfg(windows)]
pub const CLIENT_EXE: &str = "rustling-tulip-native.exe";
#[cfg(not(windows))]
pub const CLIENT_EXE: &str = "rustling-tulip-native";

/// The daemon's file name in the install folder; it is what `--restart-daemon`
/// starts.
#[cfg(windows)]
pub const DAEMON_EXE: &str = "rustling-tulipd.exe";
#[cfg(not(windows))]
pub const DAEMON_EXE: &str = "rustling-tulipd";

/// The folder inside an installed `.app` bundle that holds its executables.
const BUNDLE_EXECUTABLES: [&str; 2] = ["Contents", "MacOS"];

/// Folders older releases installed that this one no longer ships; an update removes them.
const RETIRED_DIRS: [&str; 3] = ["pwa", "pwa.old", "pwa.new"];

/// The probe file an update creates in a bundle's parent folder to prove it can
/// put a bundle there.
const UPDATE_PROBE: &str = ".rustling-tulip-update-probe";

/// This build's version, the one an update installs.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long to wait for the client to exit before checking what still runs.
const CLIENT_WAIT: Duration = Duration::from_secs(30);

/// How often the client wait looks at the process list again.
const CLIENT_POLL: Duration = Duration::from_millis(250);

/// How long a run that lost the update lock to an applying update waits for
/// it before bringing the client back anyway.
const LOCK_WAIT: Duration = Duration::from_secs(300);

/// What a run that lost the update lock records: for the client it brings
/// back under `--relaunch`, and without `--relaunch` under
/// `--restart-daemon`, for the device that asked for the update.
const NOT_APPLIED: &str = "another update is running; this one was not applied";

/// How long to wait for bridges to leave after the daemon stopped.
const BRIDGE_WAIT: Duration = Duration::from_secs(30);

/// The daemon stop must finish inside this, as for `shutdown`.
const STOP_TIMEOUT: Duration = Duration::from_secs(25);

/// How long the look for a stray daemon after an update that starts none waits for a proof.
const STRAY_LOOK_TIMEOUT: Duration = Duration::from_secs(3);

/// Exit codes: a bad command line or unresolvable folders, a failed daemon
/// stop, something still running from the install folder, a held update lock,
/// and a failed swap.
const USAGE_CODE: u8 = 1;
const STOP_FAILED_CODE: u8 = 2;
const IN_USE_CODE: u8 = 3;
const LOCKED_CODE: u8 = 4;
const SWAP_FAILED_CODE: u8 = 5;

/// True when the daemon's arguments ask for `apply-update`: the first argument
/// is exactly `apply-update`.
pub fn requested(args: impl IntoIterator<Item = OsString>) -> bool {
    args.into_iter()
        .next()
        .is_some_and(|arg| arg == "apply-update")
}

/// True when the daemon's arguments ask for its version: the first argument is
/// exactly `--version` or `-V`.
pub fn version_requested(args: impl IntoIterator<Item = OsString>) -> bool {
    args.into_iter()
        .next()
        .is_some_and(|arg| arg == "--version" || arg == "-V")
}

/// Write `rustling-tulipd <version>` to `out`.
///
/// # Errors
///
/// When the line cannot be written.
pub fn write_version(out: &mut impl Write) -> std::io::Result<()> {
    writeln!(out, "rustling-tulipd {VERSION}")
}

/// What one `apply-update` run was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The folder holding the staged files.
    pub from: PathBuf,
    /// The install folder the staged files replace their copies in.
    pub to: PathBuf,
    /// The version being replaced, as the installer read it; `None` on a first
    /// install.
    pub old_version: Option<String>,
    /// Start the client once the run ends, whatever its outcome.
    pub relaunch: bool,
    /// Start the installed daemon once the run tried the stop, even when the
    /// stop found none running, and start the client when one ran from the
    /// install folder at the start.
    pub restart_daemon: bool,
}

/// Parse the arguments after `apply-update`; `--relaunch` and
/// `--restart-daemon` are the flags that start a program once the run ends.
///
/// # Errors
///
/// An unknown argument, a flag missing its value, an `--old-version` that is
/// not UTF-8, a missing `--from` or `--to`, or a `--to` that is an `.app`
/// bundle staged from something that is not one.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> anyhow::Result<Request> {
    let mut args = args.into_iter();
    let (mut from, mut to, mut old_version, mut relaunch, mut restart_daemon) =
        (None, None, None, false, false);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--from") => from = Some(PathBuf::from(value(&mut args, "--from")?)),
            Some("--to") => to = Some(PathBuf::from(value(&mut args, "--to")?)),
            Some("--old-version") => {
                let version = value(&mut args, "--old-version")?;
                let version = version
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("--old-version is not UTF-8"))?;
                old_version = Some(version);
            }
            Some("--relaunch") => relaunch = true,
            Some("--restart-daemon") => restart_daemon = true,
            // The installer's update mode changes only what it writes to the
            // registry; the files are applied the same way.
            Some("--update") => {}
            _ => anyhow::bail!("unknown argument {}", arg.display()),
        }
    }
    let from = from.context("--from <staging folder> is required")?;
    let to = to.context("--to <install folder> is required")?;
    if is_bundle(&to) && !is_bundle(&from) {
        anyhow::bail!("--from must be a .app bundle when --to is one");
    }
    Ok(Request {
        from,
        to,
        old_version,
        relaunch,
        restart_daemon,
    })
}

fn value(args: &mut impl Iterator<Item = OsString>, flag: &str) -> anyhow::Result<OsString> {
    args.next().with_context(|| format!("{flag} needs a value"))
}

/// What a daemon stop found: a running daemon it stopped, or none running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonStopped {
    /// A running daemon was stopped.
    Stopped,
    /// No daemon was running.
    NoneRunning,
}

/// Stops the running daemon, and waits for a started one to answer.
pub trait DaemonStop {
    /// What the stop found, or `Err` with the reason it failed.
    fn stop(&self) -> Pin<Box<dyn Future<Output = Result<DaemonStopped, String>> + '_>>;

    /// Wait for a daemon to publish a handshake that proves itself, whatever
    /// its protocol versions: its handshake, no answer in time, or a refusal.
    fn ready(&self) -> Pin<Box<dyn Future<Output = HandshakeWait> + '_>>;

    /// Look briefly for a daemon that proves its handshake, without waiting
    /// for one to start: its handshake, none, or a refusal.
    fn look(&self) -> Pin<Box<dyn Future<Output = HandshakeWait> + '_>>;

    /// Retire exactly the daemon `handshake` names, never another one; `Err`
    /// with the reason it could not.
    fn retire<'a>(
        &'a self,
        handshake: &'a DaemonHandshake,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + 'a>>;
}

/// Starts a program detached from this process.
pub trait Launcher {
    /// # Errors
    ///
    /// When the program could not be started.
    fn launch(&self, program: &Path, args: &[OsString]) -> anyhow::Result<()>;
}

/// The outcome file in the updates folder that the host's app takes and
/// deletes at its launch.
pub const LAST_RESULT_FILE: &str = "last-result.json";

/// The outcome file beside [`LAST_RESULT_FILE`] written only under
/// `--restart-daemon`, an update a daemon asked for; only the daemon reads
/// and deletes it.
pub const HOST_RESULT_FILE: &str = "host-update-result.json";

/// The daemon's record, beside [`HOST_RESULT_FILE`], of which client asked
/// for the update it launched, and from and to which version.
pub const HOST_REQUEST_FILE: &str = "host-update-request.json";

/// Whatever keeps the update lock held until it is dropped.
pub type LockHold = Box<dyn std::any::Any>;

/// The lock that keeps two updates from running at once.
pub trait UpdateLock {
    /// `Ok(None)` when another process holds it.
    ///
    /// # Errors
    ///
    /// When the lock could not be created or waited on.
    fn try_lock(&self) -> anyhow::Result<Option<LockHold>>;
}

/// The outside world one run touches, so tests replace each part.
pub struct Hooks<'a> {
    pub processes: &'a dyn ProcessList,
    pub daemon: &'a dyn DaemonStop,
    pub launcher: &'a dyn Launcher,
    pub lock: &'a dyn UpdateLock,
    /// How long to wait for the client to exit.
    pub client_wait: Duration,
}

/// Apply the update `request` describes, writing one line per event to `out`,
/// record the outcome in `result_file` (and, under `--restart-daemon`, in
/// [`HOST_RESULT_FILE`] beside it) and return the exit code: `0` applied,
/// `2` the daemon did not stop, `3` something still runs from the install
/// folder, `4` another update holds the lock, `5` a file could not be swapped (every swap was rolled back). When `to` is an `.app`
/// bundle, the whole bundle is swapped by rename instead of each file, and
/// the old app is put back when that fails. Afterwards, once it tried the
/// stop, it starts the installed daemon when the stop stopped one, when the
/// stop failed, or under `--restart-daemon`, and waits for its handshake; then
/// it starts the client when `--relaunch` asks or `--restart-daemon` saw one
/// running at the start, unless a client runs from the install folder. After
/// an applied update whose stop found no daemon and that starts none, it looks
/// briefly for a daemon of another build started meanwhile and retires it.
///
/// When another update holds the lock it exits `4` without stopping the
/// daemon or changing a file; under `--relaunch` it first brings the client
/// back, at once when nothing else runs from `from`, else once the lock is
/// free or after [`LOCK_WAIT`], recording that it was not applied unless a
/// result is already there. Without `--relaunch`, under `--restart-daemon`
/// it records the same not-applied result, again unless one is already there.
///
/// A `result_file` of `None` (the updates folder did not resolve) records
/// nothing, and a `blocked` outcome keeps the run from applying: it then takes
/// the lock all the same, reports `blocked` and relaunches the client as
/// asked, but stops and starts no daemon and changes no file.
async fn run_in(
    request: &Request,
    result_file: Option<&Path>,
    blocked: Option<Outcome>,
    hooks: &Hooks<'_>,
    out: &mut impl Write,
) -> u8 {
    let Some(hold) = take_lock(request, result_file, hooks, out).await else {
        return LOCKED_CODE;
    };
    let client_was_running = client_running(&exe_folder(&request.to), hooks.processes);
    let (outcome, stop) = match blocked {
        Some(outcome) => {
            // The client that quit for this update may still be leaving.
            wait_for_clients(&exe_folder(&request.to), hooks, out).await;
            (outcome, StopState::NotAttempted)
        }
        None => apply(request, hooks, out).await,
    };
    say(out, &outcome.message);
    if let Some(result_file) = result_file {
        record(request, result_file, &outcome, Existing::Replace, out);
    }
    let end = RunEnd {
        applied: outcome.ok,
        client_was_running,
        stop,
    };
    if let Some(stray) = restart(request, end, hooks, out).await
        && let Some(result_file) = result_file
    {
        mark_host_result(request, result_file, &outcome, stray, out);
    }
    drop(hold);
    outcome.code
}

/// Take the update lock. When another holder has it (or it cannot be taken),
/// say so and, before giving up, bring the client back under `--relaunch`,
/// or else, under `--restart-daemon`, record that this run was not applied.
async fn take_lock(
    request: &Request,
    result_file: Option<&Path>,
    hooks: &Hooks<'_>,
    out: &mut impl Write,
) -> Option<LockHold> {
    match hooks.lock.try_lock() {
        Ok(Some(hold)) => return Some(hold),
        Ok(None) => say(out, "another update is running"),
        Err(err) => say(out, &format!("could not take the update lock: {err:#}")),
    }
    if request.relaunch {
        bring_back(request, result_file, hooks, out).await;
    } else if request.restart_daemon {
        record_not_applied(request, result_file, out);
    }
    None
}

/// Bring back the client that quit for a run that lost the lock: at once when
/// nothing else runs from the staging folder (no update is applying), else
/// once the lock is free, while holding it, or when [`LOCK_WAIT`] ends; and
/// only when no client runs from the install folder, recording just before
/// that this run was not applied unless a result is already there.
async fn bring_back(
    request: &Request,
    result_file: Option<&Path>,
    hooks: &Hooks<'_>,
    out: &mut impl Write,
) {
    let applying = !running_from(&exe_folder(&request.from), hooks.processes).is_empty();
    let hold = if applying {
        wait_for_lock(hooks.lock, out).await
    } else {
        // The client that quit for this update may still be leaving.
        wait_for_clients(&exe_folder(&request.to), hooks, out).await;
        None
    };
    if !client_running(&exe_folder(&request.to), hooks.processes) {
        record_not_applied(request, result_file, out);
        relaunch(request, hooks.launcher, out);
    }
    // Released here, on the thread that took it.
    drop(hold);
}

/// Record that this run lost the update lock and was not applied, leaving a result already there.
fn record_not_applied(request: &Request, result_file: Option<&Path>, out: &mut impl Write) {
    if let Some(result_file) = result_file {
        let outcome = Outcome::failed(LOCKED_CODE, NOT_APPLIED.to_string());
        record(request, result_file, &outcome, Existing::Keep, out);
    }
}

/// Try `lock` every [`CLIENT_POLL`] until it is taken or [`LOCK_WAIT`] has
/// passed, saying so then. A try that fails counts as the lock still held.
async fn wait_for_lock(lock: &dyn UpdateLock, out: &mut impl Write) -> Option<LockHold> {
    let deadline = tokio::time::Instant::now() + LOCK_WAIT;
    loop {
        tokio::time::sleep(CLIENT_POLL).await;
        if let Ok(Some(hold)) = lock.try_lock() {
            return Some(hold);
        }
        if tokio::time::Instant::now() >= deadline {
            say(
                out,
                &format!(
                    "another update still held the update lock after {} s",
                    LOCK_WAIT.as_secs()
                ),
            );
            return None;
        }
    }
}

/// [`run_in`] with a result file and nothing blocking the run.
#[cfg(test)]
async fn run(request: &Request, result_file: &Path, hooks: &Hooks<'_>, out: &mut impl Write) -> u8 {
    run_in(request, Some(result_file), None, hooks, out).await
}

/// Whether [`record`] replaces a result file already there or keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Existing {
    Replace,
    Keep,
}

/// Write `outcome` to `result_file` and, under `--restart-daemon`, to
/// [`HOST_RESULT_FILE`] beside it, leaving a file already there under
/// [`Existing::Keep`]; a write that fails is only said.
fn record(
    request: &Request,
    result_file: &Path,
    outcome: &Outcome,
    existing: Existing,
    out: &mut impl Write,
) {
    // An update a daemon asked for: the same outcome for the daemon alone,
    // which the host's app, taking its own file at launch, cannot take.
    let host_result = request
        .restart_daemon
        .then(|| result_file.with_file_name(HOST_RESULT_FILE));
    for path in std::iter::once(result_file.to_path_buf()).chain(host_result) {
        if existing == Existing::Keep && path.exists() {
            continue;
        }
        if let Err(err) = write_result(&path, request.old_version.as_deref(), outcome) {
            say(out, &format!("could not write {}: {err:#}", path.display()));
        }
    }
}

/// One folder lookup [`run_from_args`] makes.
type Resolve<'a> = &'a dyn Fn() -> anyhow::Result<PathBuf>;

/// The folder lookups [`run_from_args`] makes, so tests replace them.
struct Resolvers<'a> {
    config_dir: Resolve<'a>,
    updates_dir: Resolve<'a>,
}

/// A parsed run and the folders it found: its result file, `None` when the
/// updates folder did not resolve, and the daemon's config folder, or the line
/// that says why the run cannot apply.
struct Prepared {
    request: Request,
    result_file: Option<PathBuf>,
    config_dir: Result<PathBuf, String>,
}

/// Parse the arguments and resolve the updates folder, then the config folder.
/// A command line that does not parse is said and recorded here, and its exit
/// code is the `Err`.
fn prepare(
    args: impl IntoIterator<Item = OsString>,
    resolvers: &Resolvers<'_>,
    out: &mut impl Write,
) -> Result<Prepared, u8> {
    let request = match parse(args) {
        Ok(request) => request,
        Err(err) => {
            refuse_command_line(&format!("{err:#}"), resolvers, out);
            return Err(USAGE_CODE);
        }
    };
    let (result_file, config_dir) = match (resolvers.updates_dir)() {
        Ok(updates) => (
            Some(updates.join(LAST_RESULT_FILE)),
            (resolvers.config_dir)().map_err(|err| {
                format!("could not find the daemon's config folder: {err:#}; nothing was changed")
            }),
        ),
        Err(err) => (
            None,
            Err(format!(
                "could not find the updates folder: {err:#}; nothing was changed"
            )),
        ),
    };
    Ok(Prepared {
        request,
        result_file,
        config_dir,
    })
}

/// Say why the command line did not parse, and record it in the updates folder
/// when that resolves and holds no result yet. No request names a client to
/// relaunch, so the next launch is what reads it.
fn refuse_command_line(message: &str, resolvers: &Resolvers<'_>, out: &mut impl Write) {
    say(out, message);
    let Ok(updates) = (resolvers.updates_dir)() else {
        return;
    };
    let path = updates.join(LAST_RESULT_FILE);
    if path.exists() {
        return;
    }
    let outcome = Outcome::failed(USAGE_CODE, message.to_string());
    if let Err(err) = write_result(&path, None, &outcome) {
        say(out, &format!("could not write {}: {err:#}", path.display()));
    }
}

/// [`run_in`] a prepared run, which a folder it could not resolve keeps from
/// applying.
async fn run_prepared(prepared: &Prepared, hooks: &Hooks<'_>, out: &mut impl Write) -> u8 {
    let blocked = prepared
        .config_dir
        .as_ref()
        .err()
        .map(|message| Outcome::failed(USAGE_CODE, message.clone()));
    let result_file = prepared.result_file.as_deref();
    run_in(&prepared.request, result_file, blocked, hooks, out).await
}

/// Parse the arguments after `apply-update`, resolve the updates and config
/// folders, and [`run_in`] against this machine: its processes, its daemon, a
/// detached launch and the update mutex. A command line that does not parse
/// exits `1` untouched; a folder that does not resolve exits `1` without
/// applying, once it took the lock and relaunched the client as asked.
pub async fn run_from_args(args: impl IntoIterator<Item = OsString>, out: &mut impl Write) -> u8 {
    let resolvers = Resolvers {
        config_dir: &daemon_client::config_dir,
        updates_dir: &daemon_client::updates_dir,
    };
    let prepared = match prepare(args, &resolvers, out) {
        Ok(prepared) => prepared,
        Err(code) => return code,
    };
    // A run whose config folder did not resolve stops and waits on no daemon.
    let config_dir = prepared.config_dir.clone().unwrap_or_default();
    #[cfg(windows)]
    let lock = NamedMutex {
        name: update_core::UPDATE_MUTEX.to_string(),
    };
    #[cfg(not(windows))]
    let lock = NoLock;
    let hooks = Hooks {
        processes: &SystemProcesses,
        daemon: &ConfigDirDaemon(config_dir),
        launcher: &DetachedLauncher,
        lock: &lock,
        client_wait: CLIENT_WAIT,
    };
    run_prepared(&prepared, &hooks, out).await
}

/// How one run ended: its exit code, whether the update is in place, and the
/// line that says what happened.
struct Outcome {
    code: u8,
    ok: bool,
    message: String,
}

impl Outcome {
    fn failed(code: u8, message: String) -> Self {
        Self {
            code,
            ok: false,
            message,
        }
    }
}

/// Write one `apply-update: <message>` line. A line that cannot be written is
/// dropped: the run's outcome is in its exit code and the result file, and
/// stopping half-way through a swap over a closed pipe would be worse.
fn say(out: &mut impl Write, message: &str) {
    let _ = writeln!(out, "apply-update: {message}");
}

/// What the run's daemon stop did, which decides whether a daemon is started
/// once the run ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopState {
    NotAttempted,
    Stopped,
    NoneRunning,
    Failed,
}

async fn apply(request: &Request, hooks: &Hooks<'_>, out: &mut impl Write) -> (Outcome, StopState) {
    let bundle = is_bundle(&request.to);
    if bundle && let Err(message) = check_replaceable(&request.to) {
        return (
            Outcome::failed(SWAP_FAILED_CODE, message),
            StopState::NotAttempted,
        );
    }
    let installed = exe_folder(&request.to);
    wait_for_clients(&installed, hooks, out).await;
    // A client redials and a tracer outlives the daemon, so neither leaves
    // because of the stop: refuse before stopping anything.
    if let Some(busy) = running_from(&installed, hooks.processes)
        .iter()
        .find(|process| !is_daemon(process.exe.file_name()))
    {
        return (in_use(busy), StopState::NotAttempted);
    }
    let stop = match hooks.daemon.stop().await {
        Ok(DaemonStopped::Stopped) => StopState::Stopped,
        Ok(DaemonStopped::NoneRunning) => StopState::NoneRunning,
        Err(reason) => {
            let message = format!("could not stop the daemon: {reason}; nothing was changed");
            return (
                Outcome::failed(STOP_FAILED_CODE, message),
                StopState::Failed,
            );
        }
    };
    wait_for_bridges(&installed, hooks, out).await;
    if let Some(busy) = running_from(&installed, hooks.processes).first() {
        return (in_use(busy), stop);
    }
    (swap(request, bundle, out), stop)
}

/// Swap the staged release in: the whole bundle when `bundle`, else each
/// entry.
fn swap(request: &Request, bundle: bool, out: &mut impl Write) -> Outcome {
    if bundle {
        return match swap_bundle(&request.from, &request.to) {
            Ok(()) => {
                clean_up_bundle(&request.to, out);
                updated()
            }
            Err(message) => Outcome::failed(SWAP_FAILED_CODE, message),
        };
    }
    match swap_all(&request.from, &request.to) {
        Ok(swapped) => {
            clean_up(&request.from, &swapped, out);
            remove_retired(&request.to, out);
            updated()
        }
        Err(message) => Outcome::failed(SWAP_FAILED_CODE, message),
    }
}

/// The refusal for `busy`, which still runs from the install folder.
fn in_use(busy: &RunningExe) -> Outcome {
    Outcome::failed(
        IN_USE_CODE,
        format!(
            "{} is still running from the install folder (pid {}); nothing was changed",
            exe_name(busy).display(),
            busy.pid
        ),
    )
}

/// The file name of `process`'s exe, or its whole path when it has none.
fn exe_name(process: &RunningExe) -> &OsStr {
    process.exe.file_name().unwrap_or(process.exe.as_os_str())
}

/// The outcome of an update now in place.
fn updated() -> Outcome {
    Outcome {
        code: 0,
        ok: true,
        message: format!("updated to {VERSION}"),
    }
}

/// Wait until no client runs from `to`, or until the hooks' client wait ends,
/// saying which clients stayed.
async fn wait_for_clients(to: &Path, hooks: &Hooks<'_>, out: &mut impl Write) {
    let stayed = wait_while(to, hooks.processes, hooks.client_wait, is_client).await;
    for process in &stayed {
        say(
            out,
            &format!(
                "{} (pid {}) is still running from the install folder after {} s",
                exe_name(process).display(),
                process.pid,
                hooks.client_wait.as_secs()
            ),
        );
    }
}

/// Wait until no daemon exe runs directly from `to` (a bridge, which leaves
/// once the daemon closed its socket), or until [`BRIDGE_WAIT`] ends, saying
/// which stayed.
async fn wait_for_bridges(to: &Path, hooks: &Hooks<'_>, out: &mut impl Write) {
    let stayed = wait_while(to, hooks.processes, BRIDGE_WAIT, is_daemon).await;
    for process in &stayed {
        say(
            out,
            &format!(
                "{} (pid {}) is still running from the install folder {} s after the daemon stopped",
                exe_name(process).display(),
                process.pid,
                BRIDGE_WAIT.as_secs()
            ),
        );
    }
}

/// Look at the processes running from `to` every [`CLIENT_POLL`] until none
/// whose exe name `matches` runs or `wait` has passed, and return those still
/// running then. The deadline is tokio's clock, which a paused test runtime
/// moves with the polls the wait sleeps on.
async fn wait_while(
    to: &Path,
    processes: &dyn ProcessList,
    wait: Duration,
    matches: fn(Option<&OsStr>) -> bool,
) -> Vec<RunningExe> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let found: Vec<RunningExe> = running_from(to, processes)
            .into_iter()
            .filter(|process| matches(process.exe.file_name()))
            .collect();
        if found.is_empty() || tokio::time::Instant::now() >= deadline {
            return found;
        }
        tokio::time::sleep(CLIENT_POLL).await;
    }
}

/// Whether a client runs directly from `folder`.
fn client_running(folder: &Path, processes: &dyn ProcessList) -> bool {
    running_from(folder, processes)
        .iter()
        .any(|process| is_client(process.exe.file_name()))
}

/// The processes, this one aside, whose exe lies directly in `folder`.
fn running_from(folder: &Path, processes: &dyn ProcessList) -> Vec<RunningExe> {
    let folder = crate::normalize_process_path(folder);
    let own_pid = std::process::id();
    processes
        .running()
        .into_iter()
        .filter(|process| process.pid != own_pid)
        .filter(|process| {
            process
                .exe
                .parent()
                .is_some_and(|parent| crate::normalize_process_path(parent) == folder)
        })
        .collect()
}

fn is_client(name: Option<&OsStr>) -> bool {
    name.is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(CLIENT_EXE))
}

fn is_daemon(name: Option<&OsStr>) -> bool {
    name.is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(DAEMON_EXE))
}

/// One file put in place: the installed path, and where its old copy went
/// when there was one.
struct Swap {
    target: PathBuf,
    old: Option<PathBuf>,
}

/// A swap that failed, with the part of it that needs rolling back.
struct SwapError {
    err: std::io::Error,
    partial: Option<Swap>,
}

/// Swap every staged file in `from` into `to`, the client last. On a
/// failure, every swap made is rolled back and every `.new` file deleted, and
/// the error is the line to report.
fn swap_all(from: &Path, to: &Path) -> Result<Vec<Swap>, String> {
    let names = staged_names(from).map(swap_order).map_err(|err| {
        format!(
            "could not read {}: {err}; nothing was changed",
            from.display()
        )
    })?;
    let mut done = Vec::new();
    for name in &names {
        match swap_one(from, to, name) {
            Ok(swap) => done.push(swap),
            Err(SwapError { err, partial }) => {
                done.extend(partial);
                let mut stuck = roll_back(&done);
                stuck.extend(remove_new(to, &names));
                let name = name.display();
                return Err(if stuck.is_empty() {
                    format!("could not replace {name}: {err}; every file was put back")
                } else {
                    format!(
                        "could not replace {name}: {err}; could not put back {}",
                        stuck.join(", ")
                    )
                });
            }
        }
    }
    Ok(done)
}

/// The names of the regular files directly in `from`; any folder in the
/// staging is ignored.
fn staged_names(from: &Path) -> std::io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            names.push(entry.file_name());
        }
    }
    Ok(names)
}

/// `names` in the order they are swapped: by name, the client last, so a
/// failure before it leaves the old client whole to relaunch.
fn swap_order(mut names: Vec<OsString>) -> Vec<OsString> {
    names.sort_by(|a, b| (is_client(Some(a)), a).cmp(&(is_client(Some(b)), b)));
    names
}

/// Copy `from/name` to `to/name.new`, move `to/name` aside to `name.old` when
/// it exists, and rename `name.new` into place.
fn swap_one(from: &Path, to: &Path, name: &OsStr) -> Result<Swap, SwapError> {
    let target = to.join(name);
    let new = sibling(&target, "new");
    let old = sibling(&target, "old");
    std::fs::copy(from.join(name), &new).map_err(|err| SwapError { err, partial: None })?;
    let had_old = match std::fs::rename(&target, &old) {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return Err(SwapError { err, partial: None }),
    };
    let swap = Swap {
        target,
        old: had_old.then_some(old),
    };
    match std::fs::rename(&new, &swap.target) {
        Ok(()) => Ok(swap),
        Err(err) => Err(SwapError {
            err,
            partial: Some(swap),
        }),
    }
}

/// `path` with `.suffix` added to its file name.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

/// Undo `done`, newest first: each old copy goes back into place, and a file
/// that had none is deleted. Returns the paths that could not be restored.
fn roll_back(done: &[Swap]) -> Vec<String> {
    let mut stuck = Vec::new();
    for swap in done.iter().rev() {
        let restored = match &swap.old {
            Some(old) => std::fs::rename(old, &swap.target),
            None => match std::fs::remove_file(&swap.target) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            },
        };
        if let Err(err) = restored {
            stuck.push(format!("{} ({err})", swap.target.display()));
        }
    }
    stuck
}

/// Delete every `<name>.new` file the swap could have made in `to`; returns
/// those that could not be.
fn remove_new(to: &Path, names: &[OsString]) -> Vec<String> {
    let mut stuck = Vec::new();
    for name in names {
        let new = sibling(&to.join(name), "new");
        match std::fs::remove_file(&new) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                stuck.push(format!("{} ({err})", new.display()));
            }
            _ => {}
        }
    }
    stuck
}

/// Remove each folder of [`RETIRED_DIRS`] in `to` that is there. A link or
/// junction is never followed: it is left, as is an entry that is not a
/// folder. What is left or cannot be removed is said and never fails the update.
fn remove_retired(to: &Path, out: &mut impl Write) {
    for name in RETIRED_DIRS {
        let path = to.join(name);
        let kind = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta.file_type(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                say(out, &format!("could not remove {name}: {err}"));
                continue;
            }
        };
        if kind.is_symlink() || !kind.is_dir() {
            say(out, &format!("left {name}: not a plain folder"));
            continue;
        }
        if let Err(err) = std::fs::remove_dir_all(&path) {
            say(out, &format!("could not remove {name}: {err}"));
        }
    }
}

/// True when `path` names an `.app` bundle, whatever the case of its extension.
fn is_bundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("app"))
}

/// The folder inside the bundle at `to` that holds its executables, and where
/// the bundle's client is looked for.
fn bundle_executables(to: &Path) -> PathBuf {
    BUNDLE_EXECUTABLES
        .iter()
        .fold(to.to_path_buf(), |path, part| path.join(part))
}

/// The folder the processes running from `to` are read in: `to` itself, or
/// the bundle's executables folder.
fn exe_folder(to: &Path) -> PathBuf {
    if is_bundle(to) {
        bundle_executables(to)
    } else {
        to.to_path_buf()
    }
}

/// Where `--relaunch` starts the client: in the install folder, or inside the
/// bundle's executables folder.
fn client_path(to: &Path) -> PathBuf {
    if is_bundle(to) {
        bundle_executables(to).join(CLIENT_EXE)
    } else {
        to.join(CLIENT_EXE)
    }
}

/// Where `--restart-daemon` starts the daemon: in the install folder, or
/// inside the bundle's executables folder.
fn daemon_path(to: &Path) -> PathBuf {
    if is_bundle(to) {
        bundle_executables(to).join(DAEMON_EXE)
    } else {
        to.join(DAEMON_EXE)
    }
}

/// Why the bundle at `to` cannot be replaced by a rename, as the line to
/// report, or `Ok` when it can: a bundle the system runs translocated, or one
/// whose parent folder this process cannot write a probe file in.
fn check_replaceable(to: &Path) -> Result<(), String> {
    const REFUSED: &str = "rustling-tulip.app runs from a place the update cannot replace; \
                           move it to Applications and update again; nothing was changed";
    if to
        .components()
        .any(|part| part.as_os_str() == OsStr::new("AppTranslocation"))
    {
        return Err(REFUSED.to_string());
    }
    let Some(parent) = to.parent() else {
        return Err(REFUSED.to_string());
    };
    let probe = parent.join(UPDATE_PROBE);
    let writable = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    if writable {
        Ok(())
    } else {
        Err(REFUSED.to_string())
    }
}

/// Replace the whole bundle at `to` with the staged one at `from`: the old app
/// moves to `<name>.app.old` and the new one is renamed in, with the old app
/// put back when that rename fails.
fn swap_bundle(from: &Path, to: &Path) -> Result<(), String> {
    let old = sibling(to, "old");
    if old.exists() {
        std::fs::remove_dir_all(&old).map_err(|err| {
            format!(
                "could not remove {}: {err}; nothing was changed",
                old.display()
            )
        })?;
    }
    std::fs::rename(to, &old).map_err(|err| {
        format!(
            "could not replace {}: {err}; nothing was changed",
            to.display()
        )
    })?;
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(err) => Err(match std::fs::rename(&old, to) {
            Ok(()) => format!(
                "could not replace {}: {err}; the old app was put back",
                to.display()
            ),
            Err(back) => format!(
                "could not replace {}: {err}; could not put back the old app ({back})",
                to.display()
            ),
        }),
    }
}

/// Remove the bundle this run moved aside. What cannot be removed is reported
/// and left: the client removes it at its next launch.
fn clean_up_bundle(to: &Path, out: &mut impl Write) {
    let old = sibling(to, "old");
    if let Err(err) = std::fs::remove_dir_all(&old) {
        say(out, &format!("could not remove {}: {err}", old.display()));
    }
}

/// Remove the staging folder and the old copies this run moved aside. What
/// cannot be removed is reported and left: the installer removes the staging
/// folder after this exits (this process's own exe is in it), and the client
/// deletes leftover `.old` files at launch.
fn clean_up(from: &Path, swapped: &[Swap], out: &mut impl Write) {
    if let Err(err) = std::fs::remove_dir_all(from) {
        say(out, &format!("could not remove {}: {err}", from.display()));
    }
    for swap in swapped {
        let Some(old) = swap.old.as_ref() else {
            continue;
        };
        if let Err(err) = std::fs::remove_file(old) {
            say(out, &format!("could not remove {}: {err}", old.display()));
        }
    }
}

/// Write `{"from", "to", "ok", "message"}` to `path` atomically, creating its
/// folder first; `from` is the version replaced, `None` when unknown.
fn write_result(path: &Path, from: Option<&str>, outcome: &Outcome) -> anyhow::Result<()> {
    let record = serde_json::json!({
        "from": from,
        "to": VERSION,
        "ok": outcome.ok,
        "message": outcome.message,
    });
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("creating {}", folder.display()))?;
    }
    crate::atomic_file::write_atomic(path, &serde_json::to_vec(&record)?)
}

/// What the run did before [`restart`]: whether the update's files are in
/// place, whether a client ran from the install folder at the start, and what
/// the daemon stop did.
#[derive(Debug, Clone, Copy)]
struct RunEnd {
    applied: bool,
    client_was_running: bool,
    stop: StopState,
}

/// Once the run tried the stop, start the installed daemon when the stop
/// stopped one, when it failed, or under `--restart-daemon`, and wait for its
/// handshake (see [`start_and_wait`]); when the stop found no daemon and none
/// is started, look for a stray of another build (see [`look_for_stray`]);
/// then start the client when the run asks for one and none runs from the
/// install folder. Returns the line
/// saying a daemon of another build still runs after an applied update.
async fn restart(
    request: &Request,
    end: RunEnd,
    hooks: &Hooks<'_>,
    out: &mut impl Write,
) -> Option<String> {
    let start = match end.stop {
        StopState::NotAttempted => false,
        StopState::NoneRunning => request.restart_daemon,
        StopState::Stopped | StopState::Failed => true,
    };
    let (waited, stray) = if start {
        start_and_wait(request, end.applied, hooks, out).await
    } else {
        look_for_stray(request, end, hooks, out).await
    };
    let wanted = request.relaunch || (request.restart_daemon && end.client_was_running);
    let relaunching = wanted && !client_running(&exe_folder(&request.to), hooks.processes);
    if let Some(waited) = &waited {
        say_wait(waited, relaunching, out);
    }
    if relaunching {
        relaunch(request, hooks.launcher, out);
    }
    stray
}

/// Start the installed daemon and wait for its handshake. A client reuses a
/// daemon only once its handshake proves it, and until then would kill it to
/// start its own, so the client waits for it. When the update is `applied`
/// and a daemon of another build answers, that one daemon is retired by its
/// own handshake and the installed daemon started and waited for once more.
/// Returns the last wait's result (`None` when a start failed) and, when a
/// daemon of another build still runs, the line saying so.
async fn start_and_wait(
    request: &Request,
    applied: bool,
    hooks: &Hooks<'_>,
    out: &mut impl Write,
) -> (Option<HandshakeWait>, Option<String>) {
    if !start_daemon(request, hooks.launcher, out) {
        return (None, None);
    }
    let waited = hooks.daemon.ready().await;
    retire_other_build(request, waited, applied, hooks, out).await
}

/// After an applied update whose stop found no daemon and that starts none,
/// look briefly for a daemon of another build started during the swap and,
/// when one answers, retire it as [`start_and_wait`] does. A look that finds
/// no daemon, this build or a refusal does nothing more.
async fn look_for_stray(
    request: &Request,
    end: RunEnd,
    hooks: &Hooks<'_>,
    out: &mut impl Write,
) -> (Option<HandshakeWait>, Option<String>) {
    if !end.applied || end.stop != StopState::NoneRunning {
        return (None, None);
    }
    let looked = hooks.daemon.look().await;
    if other_build(&looked, true).is_none() {
        return (None, None);
    }
    retire_other_build(request, looked, true, hooks, out).await
}

/// When `waited` names a daemon of another build after an `applied` update,
/// retire that one daemon by its own handshake, then start the installed
/// daemon and wait for it once more. Returns the last wait's result (`None`
/// when the start failed) and, when a daemon of another build still runs, the
/// line saying so.
async fn retire_other_build(
    request: &Request,
    waited: HandshakeWait,
    applied: bool,
    hooks: &Hooks<'_>,
    out: &mut impl Write,
) -> (Option<HandshakeWait>, Option<String>) {
    let Some(stray) = other_build(&waited, applied) else {
        return (Some(waited), None);
    };
    let build = stray.build_version.clone();
    say(
        out,
        &format!("a daemon of build {build} answered instead of {VERSION}; stopping it"),
    );
    if let Err(reason) = hooks.daemon.retire(stray).await {
        tracing::warn!(%reason, pid = stray.pid, build, "could not retire the daemon of another build");
        let line =
            format!("updated to {VERSION}, but a daemon of build {build} could not be stopped");
        say(out, &line);
        return (Some(waited), Some(line));
    }
    if !start_daemon(request, hooks.launcher, out) {
        return (None, None);
    }
    let again = hooks.daemon.ready().await;
    let still = other_build(&again, true).map(|stray| {
        format!(
            "updated to {VERSION}, but a daemon of build {} still runs",
            stray.build_version
        )
    });
    if let Some(line) = &still {
        say(out, line);
    }
    (Some(again), still)
}

/// The handshake of a daemon of another build than this one, when the update
/// is `applied` and such a daemon answered; a failed update accepts any build.
fn other_build(waited: &HandshakeWait, applied: bool) -> Option<&DaemonHandshake> {
    match waited {
        HandshakeWait::Answered(handshake) if applied && handshake.build_version != VERSION => {
            Some(handshake)
        }
        _ => None,
    }
}

/// Under `--restart-daemon`, rewrite [`HOST_RESULT_FILE`] beside
/// `result_file` as not ok with `message`; a write that fails is only said.
fn mark_host_result(
    request: &Request,
    result_file: &Path,
    outcome: &Outcome,
    message: String,
    out: &mut impl Write,
) {
    if !request.restart_daemon {
        return;
    }
    let host = result_file.with_file_name(HOST_RESULT_FILE);
    let marked = Outcome::failed(outcome.code, message);
    if let Err(err) = write_result(&host, request.old_version.as_deref(), &marked) {
        say(out, &format!("could not write {}: {err:#}", host.display()));
    }
}

/// Say what the handshake wait found when no daemon answered: no answer in
/// time, naming the app's start when `relaunching`, or the refusal's reason.
fn say_wait(waited: &HandshakeWait, relaunching: bool, out: &mut impl Write) {
    let secs = daemon_client::SPAWN_WAIT_TIMEOUT.as_secs();
    match waited {
        HandshakeWait::Answered(_) => {}
        HandshakeWait::NoAnswer if relaunching => say(
            out,
            &format!(
                "the installed daemon did not answer within {secs} s; starting the app anyway"
            ),
        ),
        HandshakeWait::NoAnswer => say(
            out,
            &format!("the installed daemon did not answer within {secs} s"),
        ),
        HandshakeWait::Refused(reason) => say(
            out,
            &format!("could not read the installed daemon's handshake: {reason}"),
        ),
    }
}

/// Start the installed daemon detached from this process; `true` when it
/// started.
fn start_daemon(request: &Request, launcher: &dyn Launcher, out: &mut impl Write) -> bool {
    let daemon = daemon_path(&request.to);
    if let Err(err) = launcher.launch(&daemon, &[OsString::from("--detach")]) {
        say(
            out,
            &format!("could not start {}: {err:#}", daemon.display()),
        );
        return false;
    }
    true
}

/// Start the installed client once, telling it which version it replaced.
fn relaunch(request: &Request, launcher: &dyn Launcher, out: &mut impl Write) {
    let client = client_path(&request.to);
    let args: Vec<OsString> = request
        .old_version
        .iter()
        .flat_map(|version| [OsString::from("--updated-from"), OsString::from(version)])
        .collect();
    if let Err(err) = launcher.launch(&client, &args) {
        say(
            out,
            &format!("could not start {}: {err:#}", client.display()),
        );
    }
}

/// The daemon the config dir's `daemon.json` names, stopped the way
/// `shutdown` stops it.
struct ConfigDirDaemon(PathBuf);

impl DaemonStop for ConfigDirDaemon {
    fn stop(&self) -> Pin<Box<dyn Future<Output = Result<DaemonStopped, String>> + '_>> {
        Box::pin(async move {
            use daemon_client::Shutdown;
            match tokio::time::timeout(STOP_TIMEOUT, daemon_client::shutdown_in(&self.0)).await {
                Ok(Ok(Shutdown::Stopped)) => Ok(DaemonStopped::Stopped),
                Ok(Ok(Shutdown::NoDaemon | Shutdown::Stale)) => Ok(DaemonStopped::NoneRunning),
                Ok(Ok(Shutdown::NotProven(_))) => {
                    Err("its listener did not prove it holds its token".to_string())
                }
                Ok(Err(err)) => Err(format!("{err:#}")),
                Err(_) => Err(format!(
                    "it did not stop within {} s",
                    STOP_TIMEOUT.as_secs()
                )),
            }
        })
    }

    fn ready(&self) -> Pin<Box<dyn Future<Output = HandshakeWait> + '_>> {
        Box::pin(daemon_client::wait_for_daemon_handshake(
            &self.0,
            daemon_client::SPAWN_WAIT_TIMEOUT,
        ))
    }

    fn look(&self) -> Pin<Box<dyn Future<Output = HandshakeWait> + '_>> {
        Box::pin(daemon_client::wait_for_daemon_handshake(
            &self.0,
            STRAY_LOOK_TIMEOUT,
        ))
    }

    fn retire<'a>(
        &'a self,
        handshake: &'a DaemonHandshake,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + 'a>> {
        Box::pin(async move {
            daemon_client::retire_daemon_named(&self.0, handshake)
                .await
                .map_err(|err| format!("{err:#}"))
        })
    }
}

/// Starts a program with no console and no std handles, breaking away from the
/// installer's job when the job allows it.
struct DetachedLauncher;

impl Launcher for DetachedLauncher {
    fn launch(&self, program: &Path, args: &[OsString]) -> anyhow::Result<()> {
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
            /// What `CreateProcess` returns when the caller's job forbids breakaway.
            const ERROR_ACCESS_DENIED: i32 = 5;
            command.creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB);
            match command.spawn() {
                Ok(_) => return Ok(()),
                Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED) => {
                    command.creation_flags(DETACHED_PROCESS);
                }
                Err(err) => {
                    return Err(err).with_context(|| format!("starting {}", program.display()));
                }
            }
        }
        command
            .spawn()
            .with_context(|| format!("starting {}", program.display()))?;
        Ok(())
    }
}

/// No update lock where there is no installer.
#[cfg(not(windows))]
struct NoLock;

#[cfg(not(windows))]
impl UpdateLock for NoLock {
    fn try_lock(&self) -> anyhow::Result<Option<LockHold>> {
        Ok(Some(Box::new(())))
    }
}

/// A named Windows mutex, owned without waiting or not at all.
#[cfg(windows)]
pub struct NamedMutex {
    pub name: String,
}

#[cfg(windows)]
impl UpdateLock for NamedMutex {
    fn try_lock(&self) -> anyhow::Result<Option<LockHold>> {
        use windows::Win32::Foundation::{
            GetLastError, SetLastError, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR,
        };
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        use windows::core::PCWSTR;

        let name: Vec<u16> = self.name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: clearing the calling thread's last-error code so the mutex
        // creation's own code can be read.
        unsafe { SetLastError(WIN32_ERROR(0)) };
        // SAFETY: `name` is NUL-terminated UTF-16 that outlives the call.
        let created = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) };
        // SAFETY: reading the calling thread's last-error code right after
        // `CreateMutexW`.
        let last_error = unsafe { GetLastError() }.0;
        let (outcome, handle) = match created {
            Ok(raw) => (
                update_core::mutex_outcome(Ok(()), last_error),
                Some(MutexHandle(raw)),
            ),
            Err(_) => (
                update_core::mutex_outcome(Err(last_error), last_error),
                None,
            ),
        };
        match outcome {
            Ok(update_core::MutexOutcome::Held) => return Ok(None),
            Err(code) => {
                anyhow::bail!("creating the mutex {} failed with error {code}", self.name);
            }
            Ok(update_core::MutexOutcome::Acquired) => {}
        }
        let Some(handle) = handle else {
            anyhow::bail!("creating the mutex {} returned no handle", self.name);
        };
        // SAFETY: `handle.0` is the live mutex handle just created.
        let waited = unsafe { WaitForSingleObject(handle.0, 0) };
        if waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED {
            Ok(Some(Box::new(OwnedMutex(handle))))
        } else if waited == WAIT_TIMEOUT {
            Ok(None)
        } else {
            anyhow::bail!("waiting on the mutex {} returned {}", self.name, waited.0)
        }
    }
}

/// A mutex handle, closed on drop.
#[cfg(windows)]
struct MutexHandle(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for MutexHandle {
    fn drop(&mut self) {
        // A failed close has no one to tell: this subcommand keeps no log, and
        // the handle closes when the process exits a moment later anyway.
        // SAFETY: the handle came from `CreateMutexW`, and this value owns it
        // alone and closes it once.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// A mutex this thread owns, released on drop before its handle closes.
#[cfg(windows)]
struct OwnedMutex(MutexHandle);

#[cfg(windows)]
impl Drop for OwnedMutex {
    fn drop(&mut self) {
        // A mutex left unreleased is abandoned when the process exits, and the
        // next updater's wait takes an abandoned mutex as free, so a failed
        // release changes nothing and has no log to go to.
        // SAFETY: this thread owns the mutex behind the live handle.
        let _ = unsafe { windows::Win32::System::Threading::ReleaseMutex(self.0.0) };
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::server::test_support::ScratchDir;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    const DAEMON: &str = DAEMON_EXE;
    const TRACER: &str = "rt-tracer.exe";
    const SCRIPT: &str = "user-path.ps1";

    struct Processes(Vec<RunningExe>);

    impl ProcessList for Processes {
        fn running(&self) -> Vec<RunningExe> {
            self.0.clone()
        }
    }

    struct Daemon {
        result: Result<DaemonStopped, String>,
        stops: Cell<usize>,
        /// Whether a stop was asked for, which the leaving bridge reads.
        stopped: Cell<bool>,
        /// What each handshake wait answers, in order; once none is left, a
        /// daemon of this build answers.
        answers: RefCell<std::collections::VecDeque<HandshakeWait>>,
        readies: Cell<usize>,
        looks: Cell<usize>,
        /// What the look for a stray daemon answers; none reads as no answer.
        look_answer: RefCell<Option<HandshakeWait>>,
        /// The handshakes of the daemons the run retired, in order.
        retired: RefCell<Vec<DaemonHandshake>>,
        /// What the run asked of this daemon and of [`LoggedLaunches`], in order.
        events: RefCell<Vec<String>>,
    }

    impl Daemon {
        fn with(result: Result<DaemonStopped, String>) -> Self {
            Self {
                result,
                stops: Cell::new(0),
                stopped: Cell::new(false),
                answers: RefCell::new(std::collections::VecDeque::new()),
                readies: Cell::new(0),
                looks: Cell::new(0),
                look_answer: RefCell::new(None),
                retired: RefCell::new(Vec::new()),
                events: RefCell::new(Vec::new()),
            }
        }

        fn stopping() -> Self {
            Self::with(Ok(DaemonStopped::Stopped))
        }

        fn none_running() -> Self {
            Self::with(Ok(DaemonStopped::NoneRunning))
        }

        fn failing(reason: &str) -> Self {
            Self::with(Err(reason.to_string()))
        }

        /// A daemon that stops, and whose started copy never answers.
        fn silent() -> Self {
            Self::stopping().answering(vec![HandshakeWait::NoAnswer])
        }

        /// This daemon with its handshake waits answering `answers` in order.
        fn answering(self, answers: Vec<HandshakeWait>) -> Self {
            Self {
                answers: RefCell::new(answers.into()),
                ..self
            }
        }

        /// This daemon with its look for a stray daemon answering `answer`.
        fn looking(self, answer: HandshakeWait) -> Self {
            Self {
                look_answer: RefCell::new(Some(answer)),
                ..self
            }
        }
    }

    /// The handshake of a daemon of build `build`.
    fn handshake_of(build: &str) -> DaemonHandshake {
        DaemonHandshake {
            protocol_version: 1,
            port: 4545,
            auth_token: format!("token-{build}"),
            pid: 4545,
            supported_versions: vec![1],
            build_version: build.to_string(),
        }
    }

    impl DaemonStop for Daemon {
        fn stop(&self) -> Pin<Box<dyn Future<Output = Result<DaemonStopped, String>> + '_>> {
            self.stops.set(self.stops.get() + 1);
            self.stopped.set(true);
            self.events.borrow_mut().push("stop".to_string());
            Box::pin(std::future::ready(self.result.clone()))
        }

        fn ready(&self) -> Pin<Box<dyn Future<Output = HandshakeWait> + '_>> {
            self.readies.set(self.readies.get() + 1);
            self.events.borrow_mut().push("ready asked".to_string());
            Box::pin(async move {
                // Not answered at once, so a launch made without awaiting the
                // wait would land between the two events.
                tokio::task::yield_now().await;
                self.events.borrow_mut().push("ready answered".to_string());
                self.answers
                    .borrow_mut()
                    .pop_front()
                    .unwrap_or_else(|| HandshakeWait::Answered(handshake_of(VERSION)))
            })
        }

        fn look(&self) -> Pin<Box<dyn Future<Output = HandshakeWait> + '_>> {
            self.looks.set(self.looks.get() + 1);
            let answer = self
                .look_answer
                .borrow_mut()
                .take()
                .unwrap_or(HandshakeWait::NoAnswer);
            Box::pin(std::future::ready(answer))
        }

        fn retire<'a>(
            &'a self,
            handshake: &'a DaemonHandshake,
        ) -> Pin<Box<dyn Future<Output = Result<(), String>> + 'a>> {
            self.retired.borrow_mut().push(handshake.clone());
            self.events
                .borrow_mut()
                .push(format!("retire {}", handshake.build_version));
            Box::pin(std::future::ready(Ok(())))
        }
    }

    /// A process listed for the first `listed` looks and gone afterwards.
    struct GoneAfter {
        exe: PathBuf,
        listed: usize,
        looks: Cell<usize>,
    }

    impl ProcessList for GoneAfter {
        fn running(&self) -> Vec<RunningExe> {
            let look = self.looks.get() + 1;
            self.looks.set(look);
            if look <= self.listed {
                return vec![RunningExe {
                    pid: 4242,
                    exe: self.exe.clone(),
                }];
            }
            Vec::new()
        }
    }

    /// A process that appears once the daemon was asked to stop; `looks`
    /// counts the looks after the stop.
    struct AppearsOnStop<'a> {
        daemon: &'a Daemon,
        exe: PathBuf,
        looks: Cell<usize>,
    }

    impl ProcessList for AppearsOnStop<'_> {
        fn running(&self) -> Vec<RunningExe> {
            if !self.daemon.stopped.get() {
                return Vec::new();
            }
            self.looks.set(self.looks.get() + 1);
            vec![RunningExe {
                pid: 4242,
                exe: self.exe.clone(),
            }]
        }
    }

    /// A bridge that leaves as the daemon stops: the first two looks after the
    /// stop still find it, and every later one does not.
    struct BridgeLeavingOnStop<'a> {
        daemon: &'a Daemon,
        looks: Cell<usize>,
        exe: PathBuf,
    }

    impl ProcessList for BridgeLeavingOnStop<'_> {
        fn running(&self) -> Vec<RunningExe> {
            if self.daemon.stopped.get() {
                let look = self.looks.get() + 1;
                self.looks.set(look);
                if look <= 2 {
                    return vec![RunningExe {
                        pid: 4242,
                        exe: self.exe.clone(),
                    }];
                }
            }
            Vec::new()
        }
    }

    #[derive(Default)]
    struct Launches(RefCell<Vec<(PathBuf, Vec<OsString>)>>);

    impl Launcher for Launches {
        fn launch(&self, program: &Path, args: &[OsString]) -> anyhow::Result<()> {
            self.0
                .borrow_mut()
                .push((program.to_path_buf(), args.to_vec()));
            Ok(())
        }
    }

    /// Records every launch and fails the client's.
    #[derive(Default)]
    struct FailingClientLaunches(RefCell<Vec<(PathBuf, Vec<OsString>)>>);

    impl Launcher for FailingClientLaunches {
        fn launch(&self, program: &Path, args: &[OsString]) -> anyhow::Result<()> {
            self.0
                .borrow_mut()
                .push((program.to_path_buf(), args.to_vec()));
            if program.file_name() == Some(OsStr::new(CLIENT_EXE)) {
                anyhow::bail!("the client would not start");
            }
            Ok(())
        }
    }

    /// Records each launch's file name in the daemon's event log, so a launch
    /// is ordered against the handshake wait.
    struct LoggedLaunches<'a>(&'a Daemon);

    impl Launcher for LoggedLaunches<'_> {
        fn launch(&self, program: &Path, _args: &[OsString]) -> anyhow::Result<()> {
            let name = program.file_name().unwrap_or_default().to_string_lossy();
            self.0.events.borrow_mut().push(format!("launch {name}"));
            Ok(())
        }
    }

    struct FreeLock;

    impl UpdateLock for FreeLock {
        fn try_lock(&self) -> anyhow::Result<Option<LockHold>> {
            Ok(Some(Box::new(())))
        }
    }

    /// A lock another process holds for the first `refusals` tries, refused
    /// with an error instead when `fails`; `held` says whether a hold it gave
    /// is still alive.
    struct CountingLock {
        refusals: usize,
        fails: bool,
        tries: Cell<usize>,
        held: Rc<Cell<bool>>,
    }

    impl CountingLock {
        fn refusing(refusals: usize) -> Self {
            Self {
                refusals,
                fails: false,
                tries: Cell::new(0),
                held: Rc::new(Cell::new(false)),
            }
        }

        /// A lock whose every try fails, as when the mutex cannot be made.
        fn failing() -> Self {
            Self {
                fails: true,
                ..Self::refusing(usize::MAX)
            }
        }

        /// Whether the tries so far were all refused.
        fn refused(&self) -> bool {
            self.tries.get() <= self.refusals
        }
    }

    /// A hold [`CountingLock`] gave, which marks it free when dropped.
    struct CountedHold(Rc<Cell<bool>>);

    impl Drop for CountedHold {
        fn drop(&mut self) {
            self.0.set(false);
        }
    }

    impl UpdateLock for CountingLock {
        fn try_lock(&self) -> anyhow::Result<Option<LockHold>> {
            self.tries.set(self.tries.get() + 1);
            if self.refused() {
                if self.fails {
                    anyhow::bail!("the mutex could not be made");
                }
                return Ok(None);
            }
            self.held.set(true);
            Ok(Some(Box::new(CountedHold(Rc::clone(&self.held)))))
        }
    }

    /// `before` while `lock` has refused every try, `after` once it gave a
    /// hold.
    struct UntilLocked<'a> {
        lock: &'a CountingLock,
        before: Vec<RunningExe>,
        after: Vec<RunningExe>,
    }

    impl ProcessList for UntilLocked<'_> {
        fn running(&self) -> Vec<RunningExe> {
            if self.lock.refused() {
                self.before.clone()
            } else {
                self.after.clone()
            }
        }
    }

    /// Records each launch's program and whether `lock` was held at it.
    struct LaunchesUnderLock<'a> {
        lock: &'a CountingLock,
        seen: RefCell<Vec<(PathBuf, bool)>>,
    }

    impl Launcher for LaunchesUnderLock<'_> {
        fn launch(&self, program: &Path, _args: &[OsString]) -> anyhow::Result<()> {
            let held = self.lock.held.get();
            self.seen.borrow_mut().push((program.to_path_buf(), held));
            Ok(())
        }
    }

    /// A staged release in `from` over an installed one in `to`, with the
    /// result file under `updates/`.
    struct Fixture {
        _dir: ScratchDir,
        from: PathBuf,
        to: PathBuf,
        result: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let dir = ScratchDir::new(tag);
            let from = dir.path().join("install").join(".staging");
            let to = dir.path().join("install");
            std::fs::create_dir_all(&from).expect("create the staging folder");
            for name in [DAEMON, TRACER, CLIENT_EXE] {
                std::fs::write(to.join(name), format!("old {name}")).expect("write an old file");
            }
            for name in [DAEMON, TRACER, CLIENT_EXE, SCRIPT] {
                std::fs::write(from.join(name), format!("new {name}"))
                    .expect("write a staged file");
            }
            let result = dir.path().join("updates").join("last-result.json");
            Self {
                _dir: dir,
                from,
                to,
                result,
            }
        }

        fn request(&self, relaunch: bool) -> Request {
            self.request_with(relaunch, false)
        }

        fn request_with(&self, relaunch: bool, restart_daemon: bool) -> Request {
            Request {
                from: self.from.clone(),
                to: self.to.clone(),
                old_version: Some("0.1.0".to_string()),
                relaunch,
                restart_daemon,
            }
        }

        fn installed(&self, name: &str) -> Option<String> {
            std::fs::read_to_string(self.to.join(name)).ok()
        }

        /// Gives the install folder a `pwa` holding an old index and asset.
        fn with_installed_pwa(&self) {
            write_pwa(&self.to, "old");
        }

        /// The install folder still holds the old release, no new file and no
        /// `.new` file, and the staging folder is untouched.
        fn assert_unchanged(&self) {
            for name in [DAEMON, TRACER, CLIENT_EXE] {
                assert_eq!(
                    self.installed(name).as_deref(),
                    Some(format!("old {name}").as_str()),
                    "{name} is the old file"
                );
            }
            assert_eq!(self.installed(SCRIPT), None, "no new file was left");
            assert_eq!(self.leftovers(".new"), Vec::<String>::new());
            for name in [DAEMON, TRACER, CLIENT_EXE, SCRIPT] {
                assert!(self.from.join(name).is_file(), "{name} is still staged");
            }
        }

        /// The install folder's entries whose name ends in `suffix`.
        fn leftovers(&self, suffix: &str) -> Vec<String> {
            std::fs::read_dir(&self.to)
                .expect("list the install folder")
                .map(|entry| {
                    entry
                        .expect("read an entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .filter(|name| name.ends_with(suffix))
                .collect()
        }

        fn result_json(&self) -> serde_json::Value {
            let bytes = std::fs::read(&self.result).expect("the result file is written");
            serde_json::from_slice(&bytes).expect("the result file is JSON")
        }

        fn host_json(&self) -> serde_json::Value {
            let host = self.result.with_file_name(HOST_RESULT_FILE);
            let bytes = std::fs::read(host).expect("the host result file is written");
            serde_json::from_slice(&bytes).expect("the host result file is JSON")
        }

        /// The installer's arguments for this fixture, with `extra` after them.
        fn args(&self, extra: &[&str]) -> Vec<OsString> {
            let mut args = vec![
                OsString::from("--from"),
                self.from.clone().into_os_string(),
                OsString::from("--to"),
                self.to.clone().into_os_string(),
                OsString::from("--old-version"),
                OsString::from("0.1.0"),
            ];
            args.extend(extra.iter().map(OsString::from));
            args
        }

        /// The staged daemon of another apply-update, applying from the staging.
        fn applying(&self) -> RunningExe {
            RunningExe {
                pid: 4343,
                exe: self.from.join(DAEMON),
            }
        }
    }

    fn hooks<'a>(
        processes: &'a dyn ProcessList,
        daemon: &'a Daemon,
        launches: &'a dyn Launcher,
        lock: &'a dyn UpdateLock,
    ) -> Hooks<'a> {
        Hooks {
            processes,
            daemon,
            launcher: launches,
            lock,
            client_wait: CLIENT_WAIT,
        }
    }

    /// The daemon's start from the exe folder `folder`.
    fn daemon_start(folder: &Path) -> (PathBuf, Vec<OsString>) {
        (folder.join(DAEMON_EXE), vec![OsString::from("--detach")])
    }

    /// The client's relaunch from the exe folder `folder`.
    fn client_start(folder: &Path) -> (PathBuf, Vec<OsString>) {
        let args = ["--updated-from", "0.1.0"].map(OsString::from).to_vec();
        (folder.join(CLIENT_EXE), args)
    }

    /// The line the client wait gives up with for a client of pid 4242.
    fn client_gave_up() -> String {
        format!("{CLIENT_EXE} (pid 4242) is still running from the install folder after 30 s")
    }

    /// The in-use refusal for `exe` of pid 4242.
    fn still_running(exe: &str) -> String {
        format!("{exe} is still running from the install folder (pid 4242); nothing was changed")
    }

    async fn apply(
        fixture: &Fixture,
        request: &Request,
        processes: &dyn ProcessList,
        daemon: &Daemon,
        launches: &dyn Launcher,
    ) -> (u8, String) {
        apply_to(&fixture.result, request, processes, daemon, launches).await
    }

    async fn apply_to(
        result: &Path,
        request: &Request,
        processes: &dyn ProcessList,
        daemon: &Daemon,
        launches: &dyn Launcher,
    ) -> (u8, String) {
        let mut out = Vec::new();
        let code = run(
            request,
            result,
            &hooks(processes, daemon, launches, &FreeLock),
            &mut out,
        )
        .await;
        (code, String::from_utf8(out).expect("the output is UTF-8"))
    }

    /// A `pwa` folder under `root` holding a `<body> index` and the asset named
    /// after `body`, so a replacement is told from a merge.
    fn write_pwa(root: &Path, body: &str) {
        let pwa = root.join("pwa");
        std::fs::create_dir_all(pwa.join("assets")).expect("create the pwa folder");
        std::fs::write(pwa.join("index.html"), format!("{body} index")).expect("write the index");
        std::fs::write(pwa.join("assets").join(format!("{body}.js")), body)
            .expect("write the asset");
    }

    fn bridge_in(to: &Path) -> Processes {
        Processes(vec![RunningExe {
            pid: 4242,
            exe: to.join(DAEMON),
        }])
    }

    const APP: &str = "rustling-tulip.app";

    /// A staged `.app` bundle in `from` over an installed one in `to`, both
    /// under `Applications/`, with the result file under `updates/`.
    struct Bundle {
        _dir: ScratchDir,
        from: PathBuf,
        to: PathBuf,
        result: PathBuf,
    }

    impl Bundle {
        fn new(tag: &str) -> Self {
            let dir = ScratchDir::new(tag);
            let applications = dir.path().join("Applications");
            Self::under(dir, &applications)
        }

        /// A bundle under the folder the system mounts translocated apps in.
        fn translocated(tag: &str) -> Self {
            let dir = ScratchDir::new(tag);
            let applications = dir.path().join("AppTranslocation").join("X").join("d");
            Self::under(dir, &applications)
        }

        fn under(dir: ScratchDir, applications: &Path) -> Self {
            let to = applications.join(APP);
            let from = applications.join(".stage").join(APP);
            for (root, body) in [(&to, "old"), (&from, "new")] {
                let executables = bundle_executables(root);
                std::fs::create_dir_all(&executables).expect("create the bundle");
                std::fs::write(executables.join(CLIENT_EXE), body)
                    .expect("write the bundle's client");
            }
            let result = dir.path().join("updates").join("last-result.json");
            Self {
                _dir: dir,
                from,
                to,
                result,
            }
        }

        fn request(&self, relaunch: bool) -> Request {
            self.request_with(relaunch, false)
        }

        fn request_with(&self, relaunch: bool, restart_daemon: bool) -> Request {
            Request {
                from: self.from.clone(),
                to: self.to.clone(),
                old_version: Some("0.1.0".to_string()),
                relaunch,
                restart_daemon,
            }
        }

        fn old(&self) -> PathBuf {
            sibling(&self.to, "old")
        }

        fn result_json(&self) -> serde_json::Value {
            let bytes = std::fs::read(&self.result).expect("the result file is written");
            serde_json::from_slice(&bytes).expect("the result file is JSON")
        }
    }

    /// The client file's contents inside the bundle at `root`.
    fn bundle_client(root: &Path) -> Option<String> {
        std::fs::read_to_string(bundle_executables(root).join(CLIENT_EXE)).ok()
    }

    #[tokio::test]
    async fn apply_swaps_every_file_client_last() {
        let fixture = Fixture::new("apply-update-swap");
        let staged_daemon = RunningExe {
            pid: 7,
            exe: fixture.from.join(DAEMON),
        };
        let daemon = Daemon::stopping();
        let launches = Launches::default();

        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(vec![staged_daemon]),
            &daemon,
            &launches,
        )
        .await;

        assert_eq!(code, 0, "{out}");
        assert_eq!(out, format!("apply-update: updated to {VERSION}\n"));
        for name in [DAEMON, TRACER, CLIENT_EXE, SCRIPT] {
            assert_eq!(
                fixture.installed(name).as_deref(),
                Some(format!("new {name}").as_str()),
                "{name} is the new file"
            );
        }
        assert_eq!(fixture.leftovers(".new"), Vec::<String>::new());
        assert_eq!(fixture.leftovers(".old"), Vec::<String>::new());
        assert!(!fixture.from.exists(), "the staging folder is removed");
        assert_eq!(daemon.stops.get(), 1);
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to)],
            "the stopped daemon is started again and no client"
        );
        let order = swap_order(
            [CLIENT_EXE, TRACER, DAEMON, "zz.txt"]
                .map(OsString::from)
                .to_vec(),
        );
        assert_eq!(
            order.last().map(OsString::as_os_str),
            Some(OsStr::new(CLIENT_EXE)),
            "the client is swapped last: {order:?}"
        );
    }

    #[tokio::test]
    async fn a_failed_daemon_stop_changes_nothing() {
        let fixture = Fixture::new("apply-update-stop");
        let daemon = Daemon::failing("connection refused");
        let launches = Launches::default();

        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;

        assert_eq!(code, 2, "{out}");
        let message = "could not stop the daemon: connection refused; nothing was changed";
        assert_eq!(out, format!("apply-update: {message}\n"));
        fixture.assert_unchanged();
        assert_eq!(fixture.result_json()["message"], message);
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to)],
            "a daemon is started in case the failed stop left none"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_bridge_that_never_leaves_still_changes_nothing() {
        let fixture = Fixture::new("apply-update-bridge");
        let launches = Launches::default();

        let start = tokio::time::Instant::now();
        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &bridge_in(&fixture.to),
            &Daemon::stopping(),
            &launches,
        )
        .await;

        assert_eq!(code, 3, "{out}");
        assert!(
            start.elapsed() >= BRIDGE_WAIT,
            "the wait gave the bridge its whole window"
        );
        let gave_up = format!(
            "{DAEMON} (pid 4242) is still running from the install folder 30 s after the daemon stopped"
        );
        let message = still_running(DAEMON);
        assert_eq!(
            out,
            format!("apply-update: {gave_up}\napply-update: {message}\n")
        );
        fixture.assert_unchanged();
        assert_eq!(fixture.result_json()["message"], message.as_str());
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to)],
            "the stopped daemon, still the old build, is started again"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_bridge_that_leaves_after_the_daemon_stops_lets_the_swap_run() {
        let fixture = Fixture::new("apply-update-bridge-leaves");
        let daemon = Daemon::stopping();
        let processes = BridgeLeavingOnStop {
            daemon: &daemon,
            looks: Cell::new(0),
            exe: fixture.to.join(DAEMON),
        };

        let start = tokio::time::Instant::now();
        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &processes,
            &daemon,
            &Launches::default(),
        )
        .await;

        assert_eq!(code, 0, "{out}");
        assert!(
            start.elapsed() >= CLIENT_POLL,
            "the wait polled again for the leaving bridge"
        );
        assert_eq!(
            fixture.installed(CLIENT_EXE).as_deref(),
            Some(format!("new {CLIENT_EXE}").as_str()),
            "the client was swapped"
        );
    }

    #[tokio::test]
    async fn a_failed_rename_rolls_every_file_back() {
        let fixture = Fixture::new("apply-update-rollback");
        // A folder where the client's `.old` goes makes its rename fail after
        // every other file was swapped.
        let blocker = fixture.to.join(format!("{CLIENT_EXE}.old"));
        std::fs::create_dir_all(&blocker).expect("create the blocking folder");
        std::fs::write(blocker.join("keep"), "keep").expect("fill the blocking folder");

        let launches = Launches::default();

        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &launches,
        )
        .await;

        assert_eq!(code, 5, "{out}");
        assert_eq!(*launches.0.borrow(), vec![daemon_start(&fixture.to)]);
        assert!(
            out.starts_with(&format!("apply-update: could not replace {CLIENT_EXE}: ")),
            "{out}"
        );
        assert!(out.ends_with("; every file was put back\n"), "{out}");
        fixture.assert_unchanged();
        assert_eq!(fixture.leftovers(".old"), vec![format!("{CLIENT_EXE}.old")]);
        assert_eq!(fixture.result_json()["ok"], false);
    }

    #[tokio::test]
    async fn an_update_removes_the_folders_older_releases_installed() {
        let fixture = Fixture::new("apply-update-retired-dirs");
        fixture.with_installed_pwa();
        let stale = fixture.to.join("pwa.old");
        std::fs::create_dir_all(&stale).expect("create the stale folder");

        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &Launches::default(),
        )
        .await;

        assert_eq!(code, 0, "{out}");
        assert!(
            !fixture.to.join("pwa").exists(),
            "the old pwa folder is removed"
        );
        assert!(!stale.exists(), "the stale pwa.old folder is removed");
        for name in [DAEMON, TRACER, CLIENT_EXE, SCRIPT] {
            assert_eq!(
                fixture.installed(name).as_deref(),
                Some(format!("new {name}").as_str()),
                "{name} is the new file"
            );
        }
        assert_eq!(fixture.leftovers(".new"), Vec::<String>::new());
        assert_eq!(fixture.leftovers(".old"), Vec::<String>::new());
    }

    #[tokio::test]
    async fn an_update_leaves_a_retired_name_that_is_not_a_folder() {
        let fixture = Fixture::new("apply-update-retired-file");
        std::fs::write(fixture.to.join("pwa"), "a file").expect("write a file named pwa");

        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &Launches::default(),
        )
        .await;

        assert_eq!(code, 0, "{out}");
        assert!(
            out.contains("apply-update: left pwa: not a plain folder\n"),
            "{out}"
        );
        assert!(fixture.to.join("pwa").is_file(), "the file is left");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn an_update_leaves_a_retired_name_that_is_a_junction() {
        let fixture = Fixture::new("apply-update-retired-junction");
        let outside = fixture
            .to
            .parent()
            .expect("the install folder has a parent")
            .join("outside");
        std::fs::create_dir_all(&outside).expect("create the junction's target");
        let kept = outside.join("keep.txt");
        std::fs::write(&kept, "kept").expect("write a file in the target");
        let junction = fixture.to.join("pwa");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .output()
            .expect("run mklink");
        assert!(
            made.status.success(),
            "mklink /J failed: {}{}",
            String::from_utf8_lossy(&made.stdout),
            String::from_utf8_lossy(&made.stderr)
        );

        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &Launches::default(),
        )
        .await;

        assert_eq!(code, 0, "{out}");
        assert!(
            out.contains("apply-update: left pwa: not a plain folder\n"),
            "{out}"
        );
        assert!(
            std::fs::symlink_metadata(&junction).is_ok(),
            "the junction is left"
        );
        assert!(kept.is_file(), "the junction's target keeps its file");
    }

    #[tokio::test]
    async fn a_staged_folder_is_not_moved() {
        let fixture = Fixture::new("apply-update-staged-folder");
        let evil = fixture.from.join("evil");
        std::fs::create_dir_all(&evil).expect("create another staged folder");
        std::fs::write(evil.join("payload"), "payload").expect("fill it");

        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &Launches::default(),
        )
        .await;

        assert_eq!(code, 0, "{out}");
        assert!(
            !fixture.to.join("evil").exists(),
            "a staged folder is not moved"
        );
    }

    #[tokio::test]
    async fn a_bundle_is_swapped_whole_and_its_old_copy_removed() {
        let bundle = Bundle::new("apply-update-bundle-swap");
        let daemon = Daemon::stopping();

        let (code, out) = apply_to(
            &bundle.result,
            &bundle.request(false),
            &Processes(Vec::new()),
            &daemon,
            &Launches::default(),
        )
        .await;

        assert_eq!(code, 0, "{out}");
        assert_eq!(out, format!("apply-update: updated to {VERSION}\n"));
        assert_eq!(
            bundle_client(&bundle.to).as_deref(),
            Some("new"),
            "the new app is in place"
        );
        assert!(!bundle.old().exists(), "the old app is removed");
        assert!(!bundle.from.exists(), "the staged app is moved away");
        assert_eq!(daemon.stops.get(), 1);
    }

    #[tokio::test]
    async fn a_failed_bundle_rename_puts_the_old_app_back() {
        let bundle = Bundle::new("apply-update-bundle-rollback");
        // The staged bundle is gone by the time the swap tries to move it in, as
        // when another process removed it after the command line was checked.
        std::fs::remove_dir_all(&bundle.from).expect("remove the staged app");
        let launches = Launches::default();

        let (code, out) = apply_to(
            &bundle.result,
            &bundle.request(false),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &launches,
        )
        .await;

        assert_eq!(code, 5, "{out}");
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&bundle_executables(&bundle.to))]
        );
        assert!(
            out.starts_with(&format!(
                "apply-update: could not replace {}: ",
                bundle.to.display()
            )),
            "{out}"
        );
        assert!(out.ends_with("; the old app was put back\n"), "{out}");
        assert_eq!(
            bundle_client(&bundle.to).as_deref(),
            Some("old"),
            "the old app is back"
        );
        assert!(!bundle.old().exists(), "nothing was left aside");
        assert_eq!(bundle.result_json()["ok"], false);
    }

    #[tokio::test]
    async fn a_translocated_bundle_is_refused_untouched() {
        let bundle = Bundle::translocated("apply-update-bundle-translocated");
        let daemon = Daemon::stopping();
        let launches = Launches::default();

        let (code, out) = apply_to(
            &bundle.result,
            &bundle.request(true),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;

        assert_eq!(code, 5, "{out}");
        let message = "rustling-tulip.app runs from a place the update cannot replace; \
                       move it to Applications and update again; nothing was changed";
        assert_eq!(out, format!("apply-update: {message}\n"));
        assert_eq!(daemon.stops.get(), 0, "the daemon was left running");
        assert_eq!(
            *launches.0.borrow(),
            vec![client_start(&bundle_executables(&bundle.to))],
            "the client comes back and no daemon is started"
        );
        assert_eq!(
            bundle_client(&bundle.to).as_deref(),
            Some("old"),
            "the app is untouched"
        );
        assert_eq!(
            bundle_client(&bundle.from).as_deref(),
            Some("new"),
            "the staged app is untouched"
        );
        let parent = bundle.to.parent().expect("the bundle has a parent");
        assert!(
            !parent.join(UPDATE_PROBE).exists(),
            "the probe was removed again"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_running_inside_the_bundle_blocks_the_swap() {
        let bundle = Bundle::new("apply-update-bundle-in-use");
        let running = Processes(vec![RunningExe {
            pid: 4242,
            exe: bundle_executables(&bundle.to).join(CLIENT_EXE),
        }]);
        let daemon = Daemon::stopping();
        let launches = Launches::default();

        let (code, out) = apply_to(
            &bundle.result,
            &bundle.request(false),
            &running,
            &daemon,
            &launches,
        )
        .await;

        assert_eq!(code, 3, "{out}");
        let message = still_running(CLIENT_EXE);
        assert_eq!(
            out,
            format!(
                "apply-update: {}\napply-update: {message}\n",
                client_gave_up()
            )
        );
        assert_eq!(daemon.stops.get(), 0, "the daemon was left running");
        assert!(launches.0.borrow().is_empty(), "{:?}", launches.0.borrow());
        assert_eq!(
            bundle_client(&bundle.to).as_deref(),
            Some("old"),
            "the app is untouched"
        );
        assert_eq!(
            bundle_client(&bundle.from).as_deref(),
            Some("new"),
            "the staged app is untouched"
        );
    }

    #[tokio::test]
    async fn bundle_relaunch_runs_the_client_inside_the_bundle() {
        let bundle = Bundle::new("apply-update-bundle-relaunch");
        let launches = Launches::default();

        let (code, out) = apply_to(
            &bundle.result,
            &bundle.request(true),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &launches,
        )
        .await;

        assert_eq!(code, 0, "{out}");
        let executables = bundle_executables(&bundle.to);
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&executables), client_start(&executables)]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn restart_daemon_leaves_a_client_still_running_inside_a_bundle() {
        let bundle = Bundle::new("apply-update-bundle-restart-daemon");
        let daemon = Daemon::stopping();
        let launches = Launches::default();

        let (code, out) = apply_to(
            &bundle.result,
            &bundle.request_with(false, true),
            &Processes(vec![RunningExe {
                pid: 4242,
                exe: bundle_executables(&bundle.to).join(CLIENT_EXE),
            }]),
            &daemon,
            &launches,
        )
        .await;

        assert_eq!(code, 3, "{out}");
        let message = still_running(CLIENT_EXE);
        assert_eq!(
            out,
            format!(
                "apply-update: {}\napply-update: {message}\n",
                client_gave_up()
            )
        );
        assert_eq!(daemon.stops.get(), 0, "the daemon was left running");
        assert!(launches.0.borrow().is_empty(), "{:?}", launches.0.borrow());
    }

    #[test]
    fn a_bundle_to_needs_a_bundle_from() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        let err = parse(args(&["--to", "C:/Apps/X.app", "--from", "C:/Apps/folder"]))
            .expect_err("a folder cannot be staged into an .app bundle");
        assert_eq!(
            err.to_string(),
            "--from must be a .app bundle when --to is one"
        );
        for (to, from) in [
            ("X.app", "Stage.app"),
            ("X.APP", "Stage.app"),
            ("X.app", "Stage.APP"),
        ] {
            assert!(
                parse(args(&["--to", to, "--from", from])).is_ok(),
                "{to} from {from}"
            );
        }
    }

    #[tokio::test]
    async fn the_result_file_is_written_on_success_and_on_failure() {
        let fixture = Fixture::new("apply-update-result-ok");
        let (code, _) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &Launches::default(),
        )
        .await;
        assert_eq!(code, 0);
        assert_eq!(
            fixture.result_json(),
            serde_json::json!({
                "from": "0.1.0",
                "to": VERSION,
                "ok": true,
                "message": format!("updated to {VERSION}"),
            })
        );

        let fixture = Fixture::new("apply-update-result-failed");
        let (code, _) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(Vec::new()),
            &Daemon::failing("timed out"),
            &Launches::default(),
        )
        .await;
        assert_eq!(code, 2);
        assert_eq!(
            fixture.result_json(),
            serde_json::json!({
                "from": "0.1.0",
                "to": VERSION,
                "ok": false,
                "message": "could not stop the daemon: timed out; nothing was changed",
            })
        );
    }

    #[tokio::test]
    async fn apply_update_writes_the_host_result_only_when_restarting_the_daemon() {
        for restart_daemon in [true, false] {
            let fixture = Fixture::new(&format!("apply-update-host-result-{restart_daemon}"));
            let (code, out) = apply(
                &fixture,
                &fixture.request_with(false, restart_daemon),
                &Processes(Vec::new()),
                &Daemon::stopping(),
                &Launches::default(),
            )
            .await;
            assert_eq!(code, 0, "{out}");
            let host_result = fixture.result.with_file_name(HOST_RESULT_FILE);
            assert!(
                fixture.result.is_file(),
                "the app's result is always written"
            );
            if restart_daemon {
                let bytes = std::fs::read(&host_result).expect("the host result is written");
                let written: serde_json::Value =
                    serde_json::from_slice(&bytes).expect("the host result is JSON");
                assert_eq!(written, fixture.result_json(), "the same outcome");
            } else {
                assert!(
                    !host_result.exists(),
                    "no host result without a daemon restart"
                );
            }
        }
    }

    #[tokio::test]
    async fn the_result_records_the_old_version_it_was_given() {
        for (tag, old_version) in [("given", Some("0.0.9")), ("absent", None)] {
            let fixture = Fixture::new(&format!("apply-update-old-version-{tag}"));
            let request = Request {
                old_version: old_version.map(str::to_string),
                ..fixture.request(false)
            };
            let (code, out) = apply(
                &fixture,
                &request,
                &Processes(Vec::new()),
                &Daemon::stopping(),
                &Launches::default(),
            )
            .await;
            assert_eq!(code, 0, "{out}");
            assert_eq!(
                fixture.result_json()["from"],
                serde_json::json!(old_version),
                "{tag}"
            );
        }
    }

    #[tokio::test]
    async fn relaunch_starts_the_client_once_on_success_and_on_failure() {
        let fixture = Fixture::new("apply-update-relaunch-ok");
        let launches = Launches::default();
        let (code, _) = apply(
            &fixture,
            &fixture.request(true),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &launches,
        )
        .await;
        assert_eq!(code, 0);
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to), client_start(&fixture.to)]
        );

        let fixture = Fixture::new("apply-update-relaunch-failed");
        let daemon = Daemon::stopping();
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request(true),
            &Processes(vec![RunningExe {
                pid: 4242,
                exe: fixture.to.join(TRACER),
            }]),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 3);
        assert_eq!(out, format!("apply-update: {}\n", still_running(TRACER)));
        assert_eq!(daemon.stops.get(), 0, "the daemon was left running");
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
    }

    #[tokio::test]
    async fn restart_daemon_starts_the_daemon_when_no_client_ran() {
        let fixture = Fixture::new("apply-update-restart-daemon");
        let daemon = Daemon::stopping();
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request_with(false, true),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(*launches.0.borrow(), vec![daemon_start(&fixture.to)]);
        assert_eq!(daemon.readies.get(), 1, "the started daemon was waited for");
    }

    #[tokio::test(start_paused = true)]
    async fn restart_daemon_leaves_a_client_that_is_still_running() {
        let fixture = Fixture::new("apply-update-restart-daemon-client");
        let daemon = Daemon::stopping();
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request_with(false, true),
            &Processes(vec![RunningExe {
                pid: 4242,
                exe: fixture.to.join(CLIENT_EXE),
            }]),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 3, "{out}");
        let message = still_running(CLIENT_EXE);
        assert_eq!(
            out,
            format!(
                "apply-update: {}\napply-update: {message}\n",
                client_gave_up()
            )
        );
        assert_eq!(daemon.stops.get(), 0, "the daemon was left running");
        assert!(launches.0.borrow().is_empty(), "{:?}", launches.0.borrow());
    }

    #[tokio::test]
    async fn restart_daemon_starts_the_daemon_before_a_client_launch_that_fails() {
        let fixture = Fixture::new("apply-update-restart-daemon-failed-client");
        let launches = FailingClientLaunches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request_with(true, true),
            &Processes(Vec::new()),
            &Daemon::stopping(),
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to), client_start(&fixture.to)]
        );
    }

    #[tokio::test]
    async fn restart_daemon_starts_the_daemon_before_a_client_seen_at_the_start() {
        let fixture = Fixture::new("apply-update-restart-daemon-client-gone");
        let processes = GoneAfter {
            exe: fixture.to.join(CLIENT_EXE),
            listed: 1,
            looks: Cell::new(0),
        };
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request_with(false, true),
            &processes,
            &Daemon::stopping(),
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to), client_start(&fixture.to)]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_appears_after_the_stop_fails_without_a_second_wait() {
        let fixture = Fixture::new("apply-update-client-after-stop");
        let daemon = Daemon::stopping();
        let processes = AppearsOnStop {
            daemon: &daemon,
            exe: fixture.to.join(CLIENT_EXE),
            looks: Cell::new(0),
        };
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request(true),
            &processes,
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 3, "{out}");
        assert_eq!(
            out,
            format!("apply-update: {}\n", still_running(CLIENT_EXE))
        );
        // The bridge wait's one look, the in-use look and the relaunch's look:
        // nothing waited for the client.
        assert_eq!(processes.looks.get(), 3);
        fixture.assert_unchanged();
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to)],
            "the old daemon is started again and no second client"
        );
    }

    #[tokio::test]
    async fn success_with_no_daemon_running_starts_none() {
        let fixture = Fixture::new("apply-update-no-daemon");
        let daemon = Daemon::none_running();
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request(true),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
        assert_eq!(daemon.readies.get(), 0, "no daemon was waited for");
    }

    #[tokio::test]
    async fn a_stray_old_build_found_after_an_update_that_starts_none_is_retired() {
        let fixture = Fixture::new("apply-update-stray-after-none");
        let daemon = Daemon::none_running().looking(HandshakeWait::Answered(handshake_of("0.0.1")));
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request(true),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(retired_builds(&daemon), vec!["0.0.1".to_string()]);
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to), client_start(&fixture.to)]
        );
        assert_eq!(daemon.readies.get(), 1);
        assert_eq!(daemon.looks.get(), 1);
        assert!(
            out.contains(&format!(
                "a daemon of build 0.0.1 answered instead of {VERSION}; stopping it"
            )),
            "{out}"
        );
    }

    #[tokio::test]
    async fn a_look_that_finds_this_build_starts_nothing() {
        let fixture = Fixture::new("apply-update-look-this-build");
        let daemon = Daemon::none_running().looking(HandshakeWait::Answered(handshake_of(VERSION)));
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request(true),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert!(retired_builds(&daemon).is_empty(), "nothing was retired");
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
        assert_eq!(daemon.readies.get(), 0, "no daemon was waited for");
        assert_eq!(daemon.looks.get(), 1);
    }

    #[tokio::test]
    async fn a_failed_update_with_no_daemon_does_not_look() {
        let fixture = Fixture::new("apply-update-failed-no-look");
        // A folder where the client's `.old` goes makes its rename fail.
        let blocker = fixture.to.join(format!("{CLIENT_EXE}.old"));
        std::fs::create_dir_all(&blocker).expect("create the blocking folder");
        std::fs::write(blocker.join("keep"), "keep").expect("fill the blocking folder");
        let daemon = Daemon::none_running();
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request(false),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 5, "{out}");
        assert_eq!(daemon.looks.get(), 0, "a failed update does not look");
    }

    #[tokio::test]
    async fn a_daemon_that_never_answers_still_lets_the_client_start() {
        let fixture = Fixture::new("apply-update-silent-daemon");
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request(true),
            &Processes(Vec::new()),
            &Daemon::silent(),
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            out,
            format!(
                "apply-update: updated to {VERSION}\n\
                 apply-update: the installed daemon did not answer within 30 s; starting the app anyway\n"
            )
        );
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to), client_start(&fixture.to)]
        );
    }

    #[tokio::test]
    async fn a_daemon_that_never_answers_without_a_relaunch_says_only_that() {
        let fixture = Fixture::new("apply-update-silent-daemon-no-relaunch");
        let launches = Launches::default();
        let (code, out) = apply(
            &fixture,
            &fixture.request_with(false, true),
            &Processes(Vec::new()),
            &Daemon::silent(),
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            out,
            format!(
                "apply-update: updated to {VERSION}\n\
                 apply-update: the installed daemon did not answer within 30 s\n"
            )
        );
        assert_eq!(*launches.0.borrow(), vec![daemon_start(&fixture.to)]);
    }

    #[tokio::test]
    async fn a_refused_handshake_is_said_with_its_reason() {
        let fixture = Fixture::new("apply-update-refused-handshake");
        let launches = Launches::default();
        let daemon = Daemon::stopping().answering(vec![HandshakeWait::Refused(
            "an elevated daemon holds it".to_string(),
        )]);
        let (code, out) = apply(
            &fixture,
            &fixture.request(true),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            out,
            format!(
                "apply-update: updated to {VERSION}\n\
                 apply-update: could not read the installed daemon's handshake: an elevated daemon holds it\n"
            )
        );
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to), client_start(&fixture.to)]
        );
    }

    /// The builds of the daemons `daemon` was asked to retire.
    fn retired_builds(daemon: &Daemon) -> Vec<String> {
        daemon
            .retired
            .borrow()
            .iter()
            .map(|handshake| handshake.build_version.clone())
            .collect()
    }

    #[tokio::test]
    async fn a_daemon_of_another_build_is_retired_and_the_new_build_started() {
        let fixture = Fixture::new("apply-update-stray-retired");
        let launches = Launches::default();
        let daemon =
            Daemon::stopping().answering(vec![HandshakeWait::Answered(handshake_of("0.0.1"))]);
        let (code, out) = apply(
            &fixture,
            &fixture.request_with(false, true),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            out,
            format!(
                "apply-update: updated to {VERSION}\n\
                 apply-update: a daemon of build 0.0.1 answered instead of {VERSION}; stopping it\n"
            )
        );
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to), daemon_start(&fixture.to)]
        );
        assert_eq!(retired_builds(&daemon), vec!["0.0.1".to_string()]);
        assert_eq!(
            daemon.retired.borrow()[0].pid,
            4545,
            "the answering daemon's pid"
        );
        assert_eq!(daemon.readies.get(), 2);
        assert_eq!(fixture.host_json()["ok"], serde_json::json!(true));
        assert_eq!(fixture.result_json()["ok"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn a_daemon_of_another_build_that_remains_marks_the_host_result() {
        let fixture = Fixture::new("apply-update-stray-remains");
        let launches = Launches::default();
        let daemon = Daemon::stopping().answering(vec![
            HandshakeWait::Answered(handshake_of("0.0.1")),
            HandshakeWait::Answered(handshake_of("0.0.1")),
        ]);
        let (code, out) = apply(
            &fixture,
            &fixture.request_with(false, true),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, 0, "{out}");
        let message = format!("updated to {VERSION}, but a daemon of build 0.0.1 still runs");
        assert_eq!(
            out,
            format!(
                "apply-update: updated to {VERSION}\n\
                 apply-update: a daemon of build 0.0.1 answered instead of {VERSION}; stopping it\n\
                 apply-update: {message}\n"
            )
        );
        assert_eq!(
            *launches.0.borrow(),
            vec![daemon_start(&fixture.to), daemon_start(&fixture.to)]
        );
        assert_eq!(
            retired_builds(&daemon),
            vec!["0.0.1".to_string()],
            "no further retries"
        );
        assert_eq!(
            fixture.host_json(),
            serde_json::json!({
                "from": "0.1.0",
                "to": VERSION,
                "ok": false,
                "message": message,
            })
        );
        assert_eq!(fixture.result_json()["ok"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn a_failed_update_accepts_an_old_build_without_retiring_it() {
        let fixture = Fixture::new("apply-update-failed-old-build");
        let launches = Launches::default();
        let daemon = Daemon::failing("timed out")
            .answering(vec![HandshakeWait::Answered(handshake_of("0.0.1"))]);
        let (code, out) = apply(
            &fixture,
            &fixture.request_with(false, true),
            &Processes(Vec::new()),
            &daemon,
            &launches,
        )
        .await;
        assert_eq!(code, STOP_FAILED_CODE, "{out}");
        assert!(!out.contains("stopping it"), "{out}");
        assert!(
            retired_builds(&daemon).is_empty(),
            "the old build is never retired"
        );
        assert_eq!(*launches.0.borrow(), vec![daemon_start(&fixture.to)]);
        assert_eq!(daemon.readies.get(), 1);
        assert_eq!(fixture.host_json()["ok"], serde_json::json!(false));
    }

    #[tokio::test]
    async fn the_client_starts_only_after_the_started_daemon_answers() {
        let fixture = Fixture::new("apply-update-start-order");
        let daemon = Daemon::stopping();
        let (code, out) = apply(
            &fixture,
            &fixture.request(true),
            &Processes(Vec::new()),
            &daemon,
            &LoggedLaunches(&daemon),
        )
        .await;
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            *daemon.events.borrow(),
            vec![
                "stop".to_string(),
                format!("launch {DAEMON_EXE}"),
                "ready asked".to_string(),
                "ready answered".to_string(),
                format!("launch {CLIENT_EXE}"),
            ]
        );
    }

    #[test]
    fn restart_daemon_is_parsed() {
        let parsed = parse(["--from", "a", "--to", "b", "--restart-daemon"].map(OsString::from))
            .expect("the flags parse");
        assert!(parsed.restart_daemon);
        let parsed =
            parse(["--from", "a", "--to", "b"].map(OsString::from)).expect("the flags parse");
        assert!(!parsed.restart_daemon);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_held_update_mutex_exits_without_touching_files() {
        let fixture = Fixture::new("apply-update-held");
        let name = format!(r"Local\rustling-tulip-update-test-{}", std::process::id());
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        // A mutex is re-entrant for the thread that owns it, so another thread
        // holds it, as another updater's process would.
        let holder = std::thread::spawn({
            let name = name.clone();
            move || {
                let hold = NamedMutex { name }
                    .try_lock()
                    .expect("create the test mutex")
                    .expect("the test mutex is free");
                locked_tx.send(()).expect("signal the hold");
                let _ = release_rx.recv();
                drop(hold);
            }
        });
        locked_rx.recv().expect("the holder took the mutex");
        let daemon = Daemon::stopping();
        let launches = Launches::default();
        let lock = NamedMutex { name };
        let mut out = Vec::new();

        let code = run(
            &fixture.request(false),
            &fixture.result,
            &hooks(&Processes(Vec::new()), &daemon, &launches, &lock),
            &mut out,
        )
        .await;

        release_tx.send(()).expect("release the holder");
        holder.join().expect("the holder thread ends");
        assert_eq!(code, 4);
        assert_eq!(
            String::from_utf8(out).expect("the output is UTF-8"),
            "apply-update: another update is running\n"
        );
        fixture.assert_unchanged();
        assert!(!fixture.result.exists(), "the other update owns the result");
        assert_eq!(daemon.stops.get(), 0, "the daemon was left alone");
        assert!(launches.0.borrow().is_empty(), "no relaunch was asked for");
    }

    #[cfg(windows)]
    #[test]
    fn a_refused_update_mutex_is_released_for_the_next_attempt() {
        let name = format!(
            r"Local\rustling-tulip-update-test-handle-{}",
            std::process::id()
        );
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn({
            let name = name.clone();
            move || {
                let hold = NamedMutex { name }
                    .try_lock()
                    .expect("create the test mutex")
                    .expect("the test mutex is free");
                locked_tx.send(()).expect("signal the hold");
                release_rx.recv().expect("wait for the release");
                drop(hold);
            }
        });
        locked_rx.recv().expect("the holder took the mutex");
        let refused = NamedMutex { name: name.clone() }
            .try_lock()
            .expect("refuse the held mutex");
        assert!(refused.is_none(), "the holder owns the mutex");
        release_tx.send(()).expect("release the holder");
        holder.join().expect("the holder thread ends");
        assert!(
            NamedMutex { name }
                .try_lock()
                .expect("take the released mutex")
                .is_some(),
            "a refused attempt kept the mutex open"
        );
    }

    /// The record a run that lost the update lock leaves.
    fn not_applied() -> serde_json::Value {
        serde_json::json!({
            "from": "0.1.0",
            "to": VERSION,
            "ok": false,
            "message": "another update is running; this one was not applied",
        })
    }

    /// Run `request` against a `lock` another update holds; the exit code, the
    /// output and the daemon stops.
    async fn lose(
        fixture: &Fixture,
        request: &Request,
        processes: &dyn ProcessList,
        lock: &CountingLock,
        launches: &dyn Launcher,
    ) -> (u8, String, usize) {
        let daemon = Daemon::stopping();
        let mut out = Vec::new();
        let code = run(
            request,
            &fixture.result,
            &hooks(processes, &daemon, launches, lock),
            &mut out,
        )
        .await;
        let out = String::from_utf8(out).expect("the output is UTF-8");
        (code, out, daemon.stops.get())
    }

    #[tokio::test]
    async fn a_lost_mutex_relaunches_the_client_at_once_when_nobody_applies() {
        let fixture = Fixture::new("apply-update-lost-at-once");
        let lock = CountingLock::refusing(usize::MAX);
        let launches = Launches::default();

        let request = fixture.request_with(true, true);
        let (code, out, stops) =
            lose(&fixture, &request, &Processes(Vec::new()), &lock, &launches).await;

        assert_eq!(code, 4);
        assert_eq!(out, "apply-update: another update is running\n");
        assert_eq!(fixture.result_json(), not_applied());
        assert_eq!(fixture.host_json(), not_applied());
        assert_eq!(stops, 0, "the daemon was left alone");
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
        assert_eq!(lock.tries.get(), 1, "nobody applies, so it did not wait");
        fixture.assert_unchanged();
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_mutex_waits_for_the_quitting_client_then_relaunches() {
        let fixture = Fixture::new("apply-update-lost-quitting-client");
        let lock = CountingLock::refusing(usize::MAX);
        let processes = GoneAfter {
            exe: fixture.to.join(CLIENT_EXE),
            listed: 2,
            looks: Cell::new(0),
        };
        let launches = Launches::default();

        let request = fixture.request(true);
        let (code, out, stops) = lose(&fixture, &request, &processes, &lock, &launches).await;

        assert_eq!(code, 4);
        assert_eq!(out, "apply-update: another update is running\n");
        assert_eq!(
            lock.tries.get(),
            1,
            "nobody applies, so it did not wait for the lock"
        );
        assert_eq!(
            processes.looks.get(),
            4,
            "the staging look, two client-wait looks, then R"
        );
        assert_eq!(fixture.result_json(), not_applied());
        assert_eq!(stops, 0);
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
    }

    #[tokio::test]
    async fn a_lost_mutex_keeps_an_existing_result() {
        let fixture = Fixture::new("apply-update-lost-kept");
        let host = fixture.result.with_file_name(HOST_RESULT_FILE);
        std::fs::create_dir_all(host.parent().expect("the updates folder"))
            .expect("create the updates folder");
        for path in [&fixture.result, &host] {
            std::fs::write(path, "{\"kept\":true}").expect("write an unread result");
        }
        let lock = CountingLock::refusing(usize::MAX);
        let launches = Launches::default();

        let request = fixture.request_with(true, true);
        let (code, out, stops) =
            lose(&fixture, &request, &Processes(Vec::new()), &lock, &launches).await;

        assert_eq!(code, 4);
        assert_eq!(out, "apply-update: another update is running\n");
        for path in [&fixture.result, &host] {
            assert_eq!(
                std::fs::read_to_string(path).expect("the result is still there"),
                "{\"kept\":true}"
            );
        }
        assert_eq!(stops, 0);
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
    }

    #[tokio::test]
    async fn a_lost_mutex_without_relaunch_answers_the_host_update() {
        let fixture = Fixture::new("apply-update-lost-no-relaunch");
        let lock = CountingLock::refusing(usize::MAX);
        let launches = Launches::default();

        let request = fixture.request_with(false, true);
        let (code, out, stops) =
            lose(&fixture, &request, &Processes(Vec::new()), &lock, &launches).await;

        assert_eq!(code, 4);
        assert_eq!(out, "apply-update: another update is running\n");
        assert_eq!(fixture.host_json(), not_applied());
        assert_eq!(fixture.result_json(), not_applied());
        assert_eq!(stops, 0, "the daemon was left alone");
        assert!(launches.0.borrow().is_empty(), "no launch was made");
    }

    #[tokio::test]
    async fn a_lost_mutex_without_relaunch_keeps_an_existing_host_result() {
        let fixture = Fixture::new("apply-update-lost-no-relaunch-kept");
        let host = fixture.result.with_file_name(HOST_RESULT_FILE);
        std::fs::create_dir_all(host.parent().expect("the updates folder"))
            .expect("create the updates folder");
        let winner = serde_json::json!({
            "from": "0.1.0",
            "to": VERSION,
            "ok": true,
            "message": "updated",
        })
        .to_string();
        std::fs::write(&host, &winner).expect("write the winning update's result");
        let lock = CountingLock::refusing(usize::MAX);
        let launches = Launches::default();

        let request = fixture.request_with(false, true);
        let (code, _, _) = lose(&fixture, &request, &Processes(Vec::new()), &lock, &launches).await;

        assert_eq!(code, 4);
        assert_eq!(
            std::fs::read_to_string(&host).expect("the host result is still there"),
            winner
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_mutex_waits_for_an_applying_update_then_relaunches() {
        let fixture = Fixture::new("apply-update-lost-waits");
        let lock = CountingLock::refusing(3);
        let processes = UntilLocked {
            lock: &lock,
            before: vec![fixture.applying()],
            after: Vec::new(),
        };
        let launches = LaunchesUnderLock {
            lock: &lock,
            seen: RefCell::default(),
        };

        let (code, out, stops) = lose(
            &fixture,
            &fixture.request(true),
            &processes,
            &lock,
            &launches,
        )
        .await;

        assert_eq!(code, 4);
        assert_eq!(out, "apply-update: another update is running\n");
        assert_eq!(
            lock.tries.get(),
            4,
            "a refused try, two refused polls, then the hold"
        );
        assert_eq!(fixture.result_json(), not_applied());
        assert!(!fixture.result.with_file_name(HOST_RESULT_FILE).exists());
        assert_eq!(stops, 0);
        assert_eq!(
            *launches.seen.borrow(),
            vec![(fixture.to.join(CLIENT_EXE), true)],
            "the client starts once, while the lock is held"
        );
        assert!(!lock.held.get(), "the hold was released");
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_mutex_relaunches_nothing_when_the_holder_relaunched_a_client() {
        let fixture = Fixture::new("apply-update-lost-holder-relaunched");
        let lock = CountingLock::refusing(3);
        let processes = UntilLocked {
            lock: &lock,
            before: vec![fixture.applying()],
            after: vec![RunningExe {
                pid: 4242,
                exe: fixture.to.join(CLIENT_EXE),
            }],
        };
        let launches = Launches::default();

        let request = fixture.request_with(true, true);
        let (code, out, stops) = lose(&fixture, &request, &processes, &lock, &launches).await;

        assert_eq!(code, 4);
        assert_eq!(out, "apply-update: another update is running\n");
        assert_eq!(lock.tries.get(), 4);
        assert!(!fixture.result.exists(), "the holder owns the result");
        assert!(!fixture.result.with_file_name(HOST_RESULT_FILE).exists());
        assert_eq!(stops, 0);
        assert!(launches.0.borrow().is_empty(), "the holder's client runs");
        assert!(!lock.held.get(), "the hold was released");
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_mutex_relaunches_at_the_ceiling() {
        let fixture = Fixture::new("apply-update-lost-ceiling");
        let lock = CountingLock::refusing(usize::MAX);
        let processes = UntilLocked {
            lock: &lock,
            before: vec![fixture.applying()],
            after: Vec::new(),
        };
        let launches = Launches::default();

        let (code, out, stops) = lose(
            &fixture,
            &fixture.request(true),
            &processes,
            &lock,
            &launches,
        )
        .await;

        assert_eq!(code, 4);
        assert_eq!(
            out,
            "apply-update: another update is running\n\
             apply-update: another update still held the update lock after 300 s\n"
        );
        assert_eq!(
            lock.tries.get(),
            1201,
            "the first try and 1200 polls 250 ms apart"
        );
        assert_eq!(fixture.result_json(), not_applied());
        assert_eq!(stops, 0);
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
    }

    #[tokio::test]
    async fn a_mutex_that_cannot_be_made_counts_as_lost() {
        let fixture = Fixture::new("apply-update-lock-error");
        let lock = CountingLock::failing();
        let launches = Launches::default();

        let (code, out, stops) = lose(
            &fixture,
            &fixture.request(true),
            &Processes(Vec::new()),
            &lock,
            &launches,
        )
        .await;

        assert_eq!(code, 4);
        assert_eq!(
            out,
            "apply-update: could not take the update lock: the mutex could not be made\n"
        );
        assert_eq!(lock.tries.get(), 1);
        assert_eq!(fixture.result_json(), not_applied());
        assert_eq!(stops, 0);
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
        fixture.assert_unchanged();
    }

    /// Prepare and run `args` as [`run_from_args`] does, with `resolvers` and
    /// `hooks` in place of this machine's.
    async fn run_args(
        args: Vec<OsString>,
        resolvers: &Resolvers<'_>,
        hooks: &Hooks<'_>,
    ) -> (u8, String) {
        let mut out = Vec::new();
        let code = match prepare(args, resolvers, &mut out) {
            Ok(prepared) => run_prepared(&prepared, hooks, &mut out).await,
            Err(code) => code,
        };
        (code, String::from_utf8(out).expect("the output is UTF-8"))
    }

    #[tokio::test]
    async fn a_bad_command_line_records_and_relaunches_nothing() {
        let fixture = Fixture::new("apply-update-bad-args");
        let updates = fixture
            .result
            .parent()
            .expect("the updates folder")
            .to_path_buf();
        let found = move || Ok(updates.clone());
        let missing = || -> anyhow::Result<PathBuf> { anyhow::bail!("no profile folder") };
        let resolvers = Resolvers {
            config_dir: &missing,
            updates_dir: &found,
        };
        let lock = CountingLock::refusing(0);
        let daemon = Daemon::stopping();
        let launches = Launches::default();
        let processes = Processes(Vec::new());
        let hooks = hooks(&processes, &daemon, &launches, &lock);

        let (code, out) =
            run_args(fixture.args(&["--relaunch", "--bogus"]), &resolvers, &hooks).await;

        assert_eq!(code, 1);
        assert_eq!(out, "apply-update: unknown argument --bogus\n");
        assert_eq!(
            fixture.result_json(),
            serde_json::json!({
                "from": null,
                "to": VERSION,
                "ok": false,
                "message": "unknown argument --bogus",
            })
        );
        assert_eq!(lock.tries.get(), 0, "no lock was taken");
        assert_eq!(daemon.stops.get(), 0);
        assert!(
            launches.0.borrow().is_empty(),
            "no relaunch target is derived"
        );
        fixture.assert_unchanged();

        std::fs::write(&fixture.result, "{\"kept\":true}").expect("write an unread result");
        let (code, _) = run_args(fixture.args(&["--bogus"]), &resolvers, &hooks).await;
        assert_eq!(code, 1);
        assert_eq!(
            std::fs::read_to_string(&fixture.result).expect("the result is still there"),
            "{\"kept\":true}"
        );
    }

    #[tokio::test]
    async fn an_unresolvable_updates_folder_relaunches_without_a_result() {
        let fixture = Fixture::new("apply-update-no-updates-dir");
        let config = fixture.to.join("config");
        let found = move || Ok(config.clone());
        let missing = || -> anyhow::Result<PathBuf> { anyhow::bail!("no updates folder") };
        let resolvers = Resolvers {
            config_dir: &found,
            updates_dir: &missing,
        };
        let lock = CountingLock::refusing(0);
        let daemon = Daemon::stopping();
        let launches = Launches::default();
        let processes = Processes(Vec::new());
        let hooks = hooks(&processes, &daemon, &launches, &lock);

        let args = fixture.args(&["--relaunch", "--restart-daemon"]);
        let (code, out) = run_args(args, &resolvers, &hooks).await;

        assert_eq!(code, 1);
        assert_eq!(
            out,
            "apply-update: could not find the updates folder: no updates folder; nothing was changed\n"
        );
        assert!(!fixture.result.exists(), "no result path resolved");
        assert!(!fixture.result.with_file_name(HOST_RESULT_FILE).exists());
        assert_eq!(lock.tries.get(), 1, "the lock was taken");
        assert!(!lock.held.get(), "and released");
        assert_eq!(daemon.stops.get(), 0);
        assert_eq!(daemon.readies.get(), 0);
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
        fixture.assert_unchanged();
    }

    #[tokio::test(start_paused = true)]
    async fn an_unresolvable_updates_folder_waits_for_the_quitting_client() {
        let fixture = Fixture::new("apply-update-no-updates-dir-quitting");
        let config = fixture.to.join("config");
        let found = move || Ok(config.clone());
        let missing = || -> anyhow::Result<PathBuf> { anyhow::bail!("no updates folder") };
        let resolvers = Resolvers {
            config_dir: &found,
            updates_dir: &missing,
        };
        let lock = CountingLock::refusing(0);
        let daemon = Daemon::stopping();
        let launches = Launches::default();
        let processes = GoneAfter {
            exe: fixture.to.join(CLIENT_EXE),
            listed: 2,
            looks: Cell::new(0),
        };
        let hooks = hooks(&processes, &daemon, &launches, &lock);

        let (code, out) = run_args(fixture.args(&["--relaunch"]), &resolvers, &hooks).await;

        assert_eq!(code, 1);
        assert_eq!(
            out,
            "apply-update: could not find the updates folder: no updates folder; nothing was changed\n"
        );
        assert_eq!(
            processes.looks.get(),
            4,
            "the start look, two client-wait looks, then R"
        );
        assert_eq!(daemon.stops.get(), 0);
        assert_eq!(*launches.0.borrow(), vec![client_start(&fixture.to)]);
        fixture.assert_unchanged();
    }

    #[tokio::test]
    async fn an_unresolvable_config_folder_records_and_relaunches() {
        let fixture = Fixture::new("apply-update-no-config-dir");
        let updates = fixture
            .result
            .parent()
            .expect("the updates folder")
            .to_path_buf();
        let found = move || Ok(updates.clone());
        let missing = || -> anyhow::Result<PathBuf> { anyhow::bail!("no profile folder") };
        let resolvers = Resolvers {
            config_dir: &missing,
            updates_dir: &found,
        };
        let lock = CountingLock::refusing(0);
        let daemon = Daemon::stopping();
        let launches = Launches::default();
        let processes = Processes(Vec::new());
        let hooks = hooks(&processes, &daemon, &launches, &lock);

        let args = fixture.args(&["--relaunch", "--restart-daemon"]);
        let (code, out) = run_args(args, &resolvers, &hooks).await;

        let message =
            "could not find the daemon's config folder: no profile folder; nothing was changed";
        assert_eq!(code, 1);
        assert_eq!(out, format!("apply-update: {message}\n"));
        let record = serde_json::json!({
            "from": "0.1.0",
            "to": VERSION,
            "ok": false,
            "message": message,
        });
        assert_eq!(fixture.result_json(), record);
        assert_eq!(fixture.host_json(), record);
        assert_eq!(lock.tries.get(), 1, "the lock was taken");
        assert!(!lock.held.get(), "and released");
        assert_eq!(daemon.stops.get(), 0);
        assert_eq!(daemon.readies.get(), 0);
        assert_eq!(
            *launches.0.borrow(),
            vec![client_start(&fixture.to)],
            "no daemon is started"
        );
        fixture.assert_unchanged();
    }

    /// The install folder the installer contract test passes.
    const INSTALL: &str = r"C:\Program Files\rustling-tulip";

    /// The argument list `RtApplyUpdate` in the installer script always builds
    /// (after `apply-update`), and each piece it appends under a condition.
    fn installer_arguments(nsi: &str) -> (String, Vec<String>) {
        let body = nsi
            .split("Function RtApplyUpdate")
            .nth(1)
            .and_then(|rest| rest.split("FunctionEnd").next())
            .expect("the installer defines RtApplyUpdate");
        let (mut base, mut optional) = (None, Vec::new());
        for line in body.lines() {
            let Some(value) = line.trim().strip_prefix("StrCpy $2 ") else {
                continue;
            };
            let Some(inner) = ['\'', '"']
                .into_iter()
                .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
            else {
                continue;
            };
            if let Some(extra) = inner.strip_prefix("$2 ") {
                optional.push(extra.to_string());
            } else if let Some((_, args)) = inner.split_once(" apply-update ") {
                base = Some(args.to_string());
            }
        }
        (
            base.expect("RtApplyUpdate builds an apply-update line"),
            optional,
        )
    }

    /// `line` as the process receives it: the installer's variables filled in
    /// and split at the spaces outside double quotes.
    fn installer_tokens(line: &str) -> Vec<OsString> {
        let line = line
            .replace("$INSTDIR", INSTALL)
            .replace("$3", INSTALL)
            .replace("$OldVersion", "0.1.0");
        assert!(!line.contains('$'), "every variable is filled in: {line}");
        let (mut tokens, mut current, mut quoted) = (Vec::new(), String::new(), false);
        for ch in line.chars() {
            match ch {
                '"' => quoted = !quoted,
                ' ' if !quoted => {
                    if !current.is_empty() {
                        tokens.push(OsString::from(std::mem::take(&mut current)));
                    }
                }
                _ => current.push(ch),
            }
        }
        assert!(!quoted, "the quotes pair up: {line}");
        if !current.is_empty() {
            tokens.push(OsString::from(current));
        }
        tokens
    }

    /// The installer script's text.
    fn installer_script() -> String {
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/installer/rustling-tulip.nsi");
        std::fs::read_to_string(script).expect("read the installer script")
    }

    /// The body of the section or function that `start` opens, up to `end`.
    fn script_block<'a>(nsi: &'a str, start: &str, end: &str) -> &'a str {
        let block = nsi
            .split(start)
            .nth(1)
            .and_then(|rest| rest.split(end).next());
        assert!(block.is_some(), "the installer has {start}");
        block.unwrap_or_default()
    }

    #[test]
    fn the_installer_takes_the_installer_mutex_before_clearing_staging() {
        let nsi = installer_script();
        let section = script_block(&nsi, r#"Section "rustling-tulip" SEC_APP"#, "SectionEnd");
        let create = format!(
            r#"System::Call 'kernel32::CreateMutexW(p 0, i 0, w "{}") p .r0'"#,
            update_core::INSTALLER_MUTEX
        );
        let locked = section
            .find(&create)
            .expect("SEC_APP creates the installer mutex");
        let cleared = section
            .find(r#"RMDir /r "$INSTDIR\.staging""#)
            .expect("SEC_APP clears the staging folder");
        assert!(
            locked < cleared,
            "the mutex comes before the staging folder is cleared"
        );
        let waited = section[locked..]
            .find("kernel32::WaitForSingleObject")
            .map(|at| at + locked)
            .expect("SEC_APP waits on the installer mutex");
        assert!(
            waited < cleared,
            "the wait comes before the staging folder is cleared"
        );
    }

    #[test]
    fn the_installer_signals_the_quit_event_by_its_shared_name() {
        let nsi = installer_script();
        let ask = script_block(&nsi, "Function RtAskClientToQuit", "FunctionEnd");
        let open = format!(
            r#"kernel32::OpenEventW(i 0x0002, i 0, w "{}")"#,
            update_core::QUIT_FOR_UPDATE_EVENT
        );
        assert!(ask.contains(&open), "{ask}");
        assert!(ask.contains("kernel32::SetEvent"), "{ask}");
        assert!(
            ask.contains("StrCpy $RelaunchMode 1"),
            "a client asked to quit is relaunched: {ask}"
        );
        let section = script_block(&nsi, r#"Section "rustling-tulip" SEC_APP"#, "SectionEnd");
        let asked = section
            .find("Call RtAskClientToQuit")
            .expect("SEC_APP asks");
        let applied = section.find("Call RtApplyUpdate").expect("SEC_APP applies");
        let released = section
            .find("Call RtReleaseQuitEvent")
            .expect("SEC_APP releases");
        assert!(asked < applied && applied < released, "{section}");
        let failed = script_block(&nsi, "Function .onInstFailed", "FunctionEnd");
        assert!(failed.contains("Call RtReleaseQuitEvent"), "{failed}");
    }

    #[test]
    fn the_installers_abort_record_decodes_as_a_last_result() {
        let nsi = installer_script();
        let templates: Vec<&str> = nsi
            .lines()
            .filter_map(|line| {
                line.trim()
                    .strip_prefix("FileWrite $2 '")?
                    .strip_suffix('\'')
            })
            .filter(|template| template.contains(r#""ok":false"#))
            .collect();
        assert_eq!(
            templates.len(),
            2,
            "one record with a from version, one without"
        );
        let messages: Vec<&str> = nsi
            .lines()
            .filter_map(|line| {
                line.trim()
                    .strip_prefix("StrCpy $FailMessage \"")?
                    .strip_suffix('"')
            })
            .collect();
        assert_eq!(messages.len(), 3, "{messages:?}");
        let dir = ScratchDir::new("installer-record");
        let path = dir.path().join("last-result.json");
        for template in &templates {
            for message in &messages {
                let json = template
                    .replace("$OldVersion", "0.1.0")
                    .replace("${VERSION}", "0.2.0")
                    .replace("$FailMessage", message);
                assert!(!json.contains('$'), "every variable is filled in: {json}");
                std::fs::write(&path, &json).expect("write the record");
                let decoded = update_core::read_last_result(&path);
                let expected = update_core::LastResult {
                    from: template.contains("$OldVersion").then(|| "0.1.0".to_owned()),
                    to: "0.2.0".to_owned(),
                    ok: false,
                    message: (*message).to_owned(),
                };
                assert_eq!(decoded, Some(expected), "{json}");
            }
        }
        assert!(
            templates
                .iter()
                .any(|template| template.contains(r#""from":null"#)),
            "a first install records a null from"
        );
    }

    #[test]
    fn the_installers_abort_writes_the_host_result_under_restart_daemon() {
        let nsi = installer_script();
        let failed = script_block(&nsi, "Function .onInstFailed", "FunctionEnd");
        let update = failed
            .find("${If} $UpdateMode == 1")
            .expect(".onInstFailed records only under /UPDATE");
        let restart = failed
            .find("${If} $RestartDaemonMode == 1")
            .expect(".onInstFailed writes the host result under /RESTARTDAEMON");
        let relaunch = failed
            .find("${If} $RelaunchMode == 1")
            .expect(".onInstFailed relaunches the client under /RELAUNCH");
        assert!(
            update < restart && restart < relaunch,
            "the host result follows the last-result write under /UPDATE: {failed}"
        );
        assert!(
            failed[..restart].contains(LAST_RESULT_FILE)
                && failed[..restart].contains("Call RtWriteAbortRecord"),
            "the abort record is written first: {failed}"
        );
        assert!(
            failed[restart..relaunch].contains(HOST_RESULT_FILE),
            "the host result is written under /RESTARTDAEMON: {failed}"
        );
    }

    #[test]
    fn every_flag_set_the_installer_passes_parses() {
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/installer/rustling-tulip.nsi");
        let nsi = std::fs::read_to_string(script).expect("read the installer script");
        let (base, optional) = installer_arguments(&nsi);
        assert_eq!(base, r#"--from "$INSTDIR\.staging" --to "$3""#);
        assert_eq!(
            optional,
            [
                r#"--old-version "$OldVersion""#,
                "--update",
                "--relaunch",
                "--restart-daemon"
            ]
        );
        for mask in 0..(1_u32 << optional.len()) {
            let mut line = base.clone();
            for (bit, extra) in optional.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    line.push(' ');
                    line.push_str(extra);
                }
            }
            let parsed = parse(installer_tokens(&line));
            assert!(parsed.is_ok(), "{line}: {parsed:?}");
            let request = parsed.expect("the installer's arguments parse");
            assert_eq!(
                request,
                Request {
                    from: PathBuf::from(format!(r"{INSTALL}\.staging")),
                    to: PathBuf::from(INSTALL),
                    old_version: line.contains("--old-version").then(|| "0.1.0".to_string()),
                    relaunch: line.contains("--relaunch"),
                    restart_daemon: line.contains("--restart-daemon"),
                },
                "{line}"
            );
        }
    }

    #[test]
    fn version_flag_prints_the_build() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(version_requested(args(&["--version"])));
        for list in [&[][..], &["apply-update"], &["shutdown", "--version"]] {
            assert!(!version_requested(args(list)), "{list:?}");
        }
        let mut out = Vec::new();
        write_version(&mut out).expect("the line is written");
        assert_eq!(
            String::from_utf8(out).expect("the line is UTF-8"),
            format!("rustling-tulipd {VERSION}\n")
        );
    }

    #[test]
    fn version_requested_matches_the_short_flag() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        for list in [&["-V"][..], &["--version"][..]] {
            assert!(version_requested(args(list)), "{list:?}");
        }
        for list in [&["-v"][..], &["--ver"][..], &[][..], &["apply-update"][..]] {
            assert!(!version_requested(args(list)), "{list:?}");
        }
    }
}
