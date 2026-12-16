//! The version an agent's CLI reports, asked of its program before an
//! interactive spawn so the plugin's hook plan can leave out what that
//! version does not know. The run is the pre-create runner's, under its own
//! deadline, and each answer (a failure included) is cached per program and
//! leading arguments until one of those that names a file changes size or
//! modification time, or [`VERSION_CACHE_TTL`] passes.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use agent_api::VersionProbe;
use tracing::info;

use crate::conversations::pre_create::{self, PreCreateSpec};

/// How long a version probe may take before it is killed and the version
/// reads as unknown.
pub(super) const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a cached answer stands, whatever it is: a wrapper whose CLI
/// updates behind it, or a probe that failed once, is asked again after it.
const VERSION_CACHE_TTL: Duration = Duration::from_secs(600);

/// What [`agent_version`] probes: the plugin's probe, the resolved program and
/// its leading arguments, and the spawn's folder and environment changes.
pub(in crate::server) struct VersionInput<'a> {
    pub(in crate::server) probe: &'a VersionProbe,
    pub(in crate::server) program: &'a str,
    pub(in crate::server) leading_args: &'a [String],
    pub(in crate::server) cwd: &'a Path,
    pub(in crate::server) env_set: &'a [(String, String)],
    pub(in crate::server) env_remove: &'a [String],
}

/// One program word's file stamp: its size and modification time, or `None`
/// for a word that names no existing file.
type Stamp = Option<(u64, Option<SystemTime>)>;

/// A cached probe answer and the stamps of the words it was probed with.
#[derive(Clone)]
struct CachedVersion {
    stamps: Vec<Stamp>,
    answer: Option<String>,
    stored_at: Instant,
}

/// Every probe answer so far, keyed by program, leading args and probe args.
static CACHE: LazyLock<Mutex<HashMap<Vec<String>, CachedVersion>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The version `input`'s program reports when run with its leading args then
/// the probe's, or `None` when the run fails, prints none or is still running
/// when `expire` resolves. An answer cached for the same words whose files
/// still carry the same stamps, and stored less than [`VERSION_CACHE_TTL`]
/// ago, is answered without running anything.
pub(in crate::server) async fn agent_version(
    input: VersionInput<'_>,
    expire: impl Future<Output = ()>,
) -> Option<String> {
    let key: Vec<String> = std::iter::once(input.program.to_owned())
        .chain(input.leading_args.iter().cloned())
        .chain(input.probe.args.iter().cloned())
        .collect();
    let stamps = stamps(input.program, input.leading_args);
    if let Some(hit) = cached(&key, &stamps) {
        return hit.answer;
    }
    let answer = fresh_agent_version(input, expire).await;
    lock().insert(
        key,
        CachedVersion {
            stamps,
            answer: answer.clone(),
            stored_at: Instant::now(),
        },
    );
    answer
}

/// The version `input`'s program reports, asked now whatever the cache
/// holds, and left out of it: `None` when the run fails, prints none or is
/// still running when `expire` resolves.
pub(in crate::server) async fn fresh_agent_version(
    input: VersionInput<'_>,
    expire: impl Future<Output = ()>,
) -> Option<String> {
    let spec = PreCreateSpec {
        program: input.program.to_owned(),
        args: input
            .leading_args
            .iter()
            .chain(&input.probe.args)
            .cloned()
            .collect(),
        cwd: input.cwd.to_path_buf(),
        env_set: input.env_set.to_vec(),
        env_remove: input.env_remove.to_vec(),
    };
    let answer = pre_create::run_until_parsed(spec, input.probe.parse, expire).await;
    info!(version = ?answer, "agent version probe");
    answer
}

/// The stamp of `program` and of each of `leading_args`, in order.
fn stamps(program: &str, leading_args: &[String]) -> Vec<Stamp> {
    std::iter::once(program)
        .chain(leading_args.iter().map(String::as_str))
        .map(|word| {
            std::fs::metadata(word)
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map(|meta| (meta.len(), meta.modified().ok()))
        })
        .collect()
}

/// The entry cached for `key` when its stamps are still `stamps` and it has
/// not expired.
fn cached(key: &[String], stamps: &[Stamp]) -> Option<CachedVersion> {
    let now = Instant::now();
    lock()
        .get(key)
        .filter(|entry| entry.stamps == stamps && is_fresh(entry.stored_at, now))
        .cloned()
}

/// Whether an entry stored at `stored_at` still stands at `now`: less than
/// [`VERSION_CACHE_TTL`] has passed.
fn is_fresh(stored_at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(stored_at) < VERSION_CACHE_TTL
}

#[cfg(test)]
mod freshness_tests {
    use super::*;

    #[test]
    fn a_cached_version_expires_after_ten_minutes() {
        let stored_at = Instant::now();
        let at = |secs| stored_at + Duration::from_secs(secs);
        assert!(is_fresh(stored_at, at(599)), "599 s after: fresh");
        assert!(!is_fresh(stored_at, at(600)), "600 s after: expired");
        assert!(!is_fresh(stored_at, at(601)), "601 s after: expired");
    }
}

/// The cache, taken over from a holder that panicked.
fn lock() -> MutexGuard<'static, HashMap<Vec<String>, CachedVersion>> {
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(all(test, windows))]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::server::test_support::ScratchDir;

    /// The hang guard on a probe test's child, failing as "hung".
    const PROBE_CEILING: Duration = Duration::from_secs(120);

    /// The first whole line's first word.
    fn first_word(out: &str) -> Option<String> {
        let (line, _) = out.split_once('\n')?;
        line.split_whitespace().next().map(str::to_owned)
    }

    fn probe() -> VersionProbe {
        VersionProbe {
            args: Vec::new(),
            parse: first_word,
        }
    }

    /// The version `powershell.exe` with `leading_args` reports in `scratch`,
    /// under a deadline that never fires: the run ends on the child.
    async fn probed(scratch: &ScratchDir, leading_args: &[String]) -> Option<String> {
        let probe = probe();
        tokio::time::timeout(
            PROBE_CEILING,
            agent_version(
                VersionInput {
                    probe: &probe,
                    program: "powershell.exe",
                    leading_args,
                    cwd: scratch.path(),
                    env_set: &[],
                    env_remove: &[],
                },
                std::future::pending(),
            ),
        )
        .await
        .expect("hung: the version probe never ended")
    }

    /// `-NoProfile -Command <script>`, the script ending in a comment naming
    /// `scratch` so each test's cache key is its own.
    fn command(scratch: &ScratchDir, script: &str) -> Vec<String> {
        vec![
            "-NoProfile".to_owned(),
            "-Command".to_owned(),
            format!("{script} # {}", scratch.path().display()),
        ]
    }

    #[tokio::test]
    async fn a_probe_reads_the_printed_version() {
        let scratch = ScratchDir::new("version-printed");
        let args = command(&scratch, "Write-Output '2.1.150 (Claude Code)'");
        assert_eq!(probed(&scratch, &args).await.as_deref(), Some("2.1.150"));
    }

    #[tokio::test]
    async fn a_failed_probe_reads_as_unknown() {
        let scratch = ScratchDir::new("version-failed");
        let args = command(&scratch, "exit 3");
        assert_eq!(probed(&scratch, &args).await, None);
    }

    #[tokio::test]
    async fn the_version_is_probed_once_per_program_stamp() {
        let scratch = ScratchDir::new("version-cached");
        let counter = scratch.path().join("runs.txt");
        let script = scratch.path().join("probe.ps1");
        let body = format!(
            "Add-Content -Path '{}' -Value 'run'\nWrite-Output '2.1.150 (Claude Code)'\n",
            counter.display()
        );
        std::fs::write(&script, &body).expect("write probe.ps1");
        let args = vec![
            "-NoProfile".to_owned(),
            "-ExecutionPolicy".to_owned(),
            "Bypass".to_owned(),
            "-File".to_owned(),
            script.to_string_lossy().into_owned(),
        ];
        let runs = || std::fs::read_to_string(&counter).map_or(0, |text| text.lines().count());
        assert_eq!(probed(&scratch, &args).await.as_deref(), Some("2.1.150"));
        assert_eq!(probed(&scratch, &args).await.as_deref(), Some("2.1.150"));
        assert_eq!(runs(), 1, "the second call answered from the cache");
        std::fs::write(&script, format!("# changed\n{body}")).expect("rewrite probe.ps1");
        assert_eq!(probed(&scratch, &args).await.as_deref(), Some("2.1.150"));
        assert_eq!(runs(), 2, "a changed script is probed again");
    }
}
