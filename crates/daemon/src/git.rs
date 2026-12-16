//! Thin wrappers around `git` invocations the daemon needs.

use anyhow::{Context as _, anyhow};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Mutex as AsyncMutex;
use tracing::{debug, info, warn};

/// On Windows, suppresses the brief console window flash that would otherwise
/// appear for each git child. No-op on other platforms.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Environment forced onto network git invocations so a repo with expired or
/// missing credentials fails fast instead of blocking on a prompt. A blocked
/// fetch would hold the per-repo lock forever and wedge every other git call
/// for that repo — status refreshes, worktree adds, the lot.
const NON_INTERACTIVE_ENV: &[(&str, &str)] =
    &[("GIT_TERMINAL_PROMPT", "0"), ("GCM_INTERACTIVE", "never")];

/// Ceiling on a single fetch. Fetches run off the spawn path, but they still
/// hold the per-repo lock, so an unbounded one stalls that repo's other git
/// work. Twenty seconds is long enough for a slow-but-working remote and
/// short enough that a dead one doesn't linger.
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

/// Process-wide registry of per-repo async mutexes. Two `git` invocations
/// against the same repo serialize through this; invocations against
/// different repos still run in parallel. Without this, concurrent
/// `git worktree add` / `worktree remove` calls (which the daemon issues
/// e.g. when a user spawns a workspace immediately after killing a session)
/// contend on `.git/index.lock` and can stall for tens of seconds on
/// Windows under antivirus load. Path keys are not canonicalized — callers
/// pass the path string from the registry which is already consistent.
fn repo_locks() -> &'static StdMutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>> {
    static REGISTRY: OnceLock<StdMutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn repo_lock(repo: &Path) -> Arc<AsyncMutex<()>> {
    let mut guard = repo_locks()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(
        guard
            .entry(repo.to_path_buf())
            .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
    )
}

async fn run_git(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    run_git_inner(repo, args, false).await
}

/// Like [`run_git`] but for invocations that touch the network. Forces
/// [`NON_INTERACTIVE_ENV`] so a credential prompt can't hang the child, and
/// sets `kill_on_drop` so abandoning the future (via a timeout) actually
/// reaps the process instead of leaving it holding the per-repo lock.
async fn run_git_network(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    run_git_inner(repo, args, true).await
}

async fn run_git_inner(repo: &Path, args: &[&str], network: bool) -> anyhow::Result<String> {
    // Per-invocation timing logged at debug; bumped to info when slower than
    // 500ms so the user sees outliers without flipping log filters. Worktree
    // operations on Windows commonly hit several seconds and we want that to
    // surface during slow-spawn investigations.
    //
    // The pre-spawn "begin" line is debug-level like the timing line, but it
    // exists so a git call that hangs (lock contention, network probe,
    // antivirus) leaves a trail: `output.await` never returns, so the
    // post-completion timing log never fires without it.
    let started = std::time::Instant::now();
    let lock = repo_lock(repo);
    let _guard = lock.lock().await;
    let acquired_after_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if acquired_after_ms >= 100 {
        tracing::info!(
            waited_ms = acquired_after_ms,
            ?args,
            repo = %repo.display(),
            "git invocation: waited on per-repo lock"
        );
    }
    tracing::debug!(?args, repo = %repo.display(), "git invocation: begin");
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if network {
        for (key, value) in NON_INTERACTIVE_ENV {
            cmd.env(key, value);
        }
        cmd.kill_on_drop(true);
    }
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .output()
        .await
        .with_context(|| format!("spawning git {args:?}"))?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if elapsed_ms >= 500 {
        tracing::info!(elapsed_ms, ?args, "slow git invocation");
    } else {
        debug!(elapsed_ms, ?args, "git invocation");
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!(
            "git {args:?} failed with status {}: {stderr}",
            output.status,
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub async fn current_branch(repo: &Path) -> anyhow::Result<Option<String>> {
    let stdout = run_git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    let trimmed = stdout.trim();
    Ok((!trimmed.is_empty() && trimmed != "HEAD").then(|| trimmed.to_string()))
}

/// Whether the folder at `path` is a git repository: its root holds `.git`,
/// a folder or a file (a linked worktree or a submodule). A repo with no
/// commits counts; [`is_initialized`] is the stricter check. Only stats the
/// path, so it is cheap enough to call per repo on the async path.
#[must_use]
pub fn folder_has_git(path: &Path) -> bool {
    path.join(".git").exists()
}

/// Whether `repo` is a usable git working tree — i.e. it has both a `.git`
/// entry AND at least one commit. Folders that are not git repos, or were
/// just `git init`'d without an initial commit, return `false`. Callers use
/// this to decide whether to run branch/worktree operations or treat the
/// path as a plain directory.
pub async fn is_initialized(repo: &Path) -> bool {
    run_git(repo, &["rev-parse", "--verify", "HEAD"])
        .await
        .is_ok()
}

pub async fn default_branch(repo: &Path) -> Option<String> {
    let candidates = ["main", "master", "trunk"];
    for c in candidates {
        if run_git(repo, &["rev-parse", "--verify", c]).await.is_ok() {
            return Some(c.to_string());
        }
    }
    current_branch(repo).await.ok().flatten()
}

pub async fn list_branches(repo: &Path) -> anyhow::Result<Vec<String>> {
    let stdout = run_git(
        repo,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
    )
    .await?;
    Ok(stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect())
}

/// Remote-tracking branches as short names (`origin/main`). Kept separate
/// from [`list_branches`] so callers that ask "does this *local* branch
/// exist" keep their exact meaning. `<remote>/HEAD` is dropped — it's a
/// symbolic alias, not something a user would base work on.
pub async fn list_remote_branches(repo: &Path) -> anyhow::Result<Vec<String>> {
    let stdout = run_git(
        repo,
        &["for-each-ref", "--format=%(refname:short)", "refs/remotes/"],
    )
    .await?;
    Ok(stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.ends_with("/HEAD"))
        .map(String::from)
        .collect())
}

/// Configured remote names, `origin` first when present. Ordering matters:
/// callers probing for a remote-tracking counterpart should land on `origin`
/// before some incidental second remote.
pub async fn remotes(repo: &Path) -> Vec<String> {
    let Ok(stdout) = run_git(repo, &["remote"]).await else {
        return Vec::new();
    };
    let mut names: Vec<String> = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    names.sort_by_key(|r| r != "origin");
    names
}

/// Whether the fully-qualified `refname` (e.g. `refs/remotes/origin/main`)
/// exists. Uses `show-ref --verify` rather than `rev-parse`, which would
/// happily DWIM a bare name onto a tag or a remote-tracking ref and report
/// success for a local branch that doesn't exist.
pub async fn full_ref_exists(repo: &Path, refname: &str) -> bool {
    run_git(repo, &["show-ref", "--verify", "--quiet", refname])
        .await
        .is_ok()
}

/// The remote-tracking ref shadowing local branch `branch`, as a short name
/// (`origin/main`), or `None` when no remote carries that branch.
pub async fn remote_tracking_for(repo: &Path, branch: &str) -> Option<String> {
    let remotes = remotes(repo).await;
    // A base that already names a remote resolves to itself — re-prefixing
    // would ask for `origin/origin/main`.
    for remote in &remotes {
        if branch.starts_with(&format!("{remote}/")) {
            return full_ref_exists(repo, &format!("refs/remotes/{branch}"))
                .await
                .then(|| branch.to_string());
        }
    }
    for remote in &remotes {
        let short = format!("{remote}/{branch}");
        if full_ref_exists(repo, &format!("refs/remotes/{short}")).await {
            return Some(short);
        }
    }
    None
}

/// Resolve the ref a *new* branch should fork from, preferring the
/// remote-tracking counterpart of `base` when one exists.
///
/// In a repo driven entirely through worktrees, the local default branch
/// never advances: every session forks off it, works, and pushes to the
/// remote, leaving the primary working tree's `main` pinned wherever it was
/// last checked out by hand. Forking from `origin/main` makes "base off
/// main" mean what it looks like it means. Falls back to `base` verbatim
/// when there is no remote-tracking counterpart — no remote configured,
/// never fetched, or `base` is a raw SHA or tag.
pub async fn resolve_base_ref(repo: &Path, base: &str) -> String {
    remote_tracking_for(repo, base)
        .await
        .unwrap_or_else(|| base.to_string())
}

/// `(ahead, behind)` of `left` relative to `right`: commits reachable from
/// `left` but not `right`, and vice versa. `None` when either ref is missing.
pub async fn ahead_behind(repo: &Path, left: &str, right: &str) -> Option<(u32, u32)> {
    let range = format!("{left}...{right}");
    let stdout = run_git(repo, &["rev-list", "--left-right", "--count", &range])
        .await
        .ok()?;
    parse_ahead_behind(&stdout)
}

fn parse_ahead_behind(stdout: &str) -> Option<(u32, u32)> {
    let mut parts = stdout.lines().next()?.split_whitespace();
    let ahead = parts.next()?.parse().ok()?;
    let behind = parts.next()?.parse().ok()?;
    Some((ahead, behind))
}

/// Abbreviated SHA of `HEAD` at `path`, which may be a worktree rather than
/// the primary repo directory.
pub async fn head_short_sha(path: &Path) -> Option<String> {
    let stdout = run_git(path, &["rev-parse", "--short", "HEAD"])
        .await
        .ok()?;
    let trimmed = stdout.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// `git fetch --prune` against the default remote, bounded by
/// [`FETCH_TIMEOUT`] and hardened against credential prompts.
///
/// Callers treat failure as advisory: a fetch is a freshness improvement,
/// never a precondition. A repo with no remote is a no-op success.
pub async fn fetch(repo: &Path) -> anyhow::Result<()> {
    if remotes(repo).await.is_empty() {
        return Ok(());
    }
    let fut = run_git_network(
        repo,
        &[
            "-c",
            "credential.interactive=false",
            "fetch",
            "--prune",
            "--quiet",
        ],
    );
    match tokio::time::timeout(FETCH_TIMEOUT, fut).await {
        Ok(result) => result.map(|_| ()),
        Err(_) => Err(anyhow!(
            "git fetch in {} timed out after {}s",
            repo.display(),
            FETCH_TIMEOUT.as_secs()
        )),
    }
}

/// Return all non-main worktrees for `repo` as `(branch, path)` pairs.
///
/// The main worktree (first entry from `git worktree list --porcelain`) is
/// always omitted — callers only want additional worktrees created via
/// `git worktree add`. Worktrees in a detached-HEAD state (no `branch` line
/// in the porcelain output) are included with an empty branch string.
///
/// A prunable entry is left out: git reports one whose folder is gone, so
/// there is nothing to launch or reuse there — the next [`worktree_add`]
/// drops its stale registration.
pub async fn list_worktrees(repo: &Path) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let stdout = run_git(repo, &["worktree", "list", "--porcelain"]).await?;
    // First entry is always the main worktree; skip it.
    Ok(parse_worktree_list(&stdout)
        .into_iter()
        .skip(1)
        .filter(|entry| !entry.prunable)
        .map(|entry| (entry.branch, entry.path))
        .collect())
}

/// Every folder `git worktree list` names for `repo`, main worktree first and
/// prunable entries left out, in git's own spelling. A folder is named here
/// on git's word alone: git checks no back-link and does not see a junction
/// swapped in, so a caller deciding access checks the folder itself. Bounded
/// like every [`git_inspect`](crate::git_inspect) read, and takes no repo lock.
///
/// `-z`, since a newline in a name can forge an entry on a Unix host. A git
/// too old for it exits non-zero, which is an error here.
pub(crate) async fn worktree_folders(repo: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let stdout =
        crate::git_inspect::run_git_read(repo, &["worktree", "list", "--porcelain", "-z"]).await?;
    Ok(folders_in_z_list(&stdout))
}

/// The folders of `git worktree list --porcelain -z` output, prunable ones
/// left out.
fn folders_in_z_list(stdout: &str) -> Vec<PathBuf> {
    parse_worktree_fields(stdout.split('\0'))
        .into_iter()
        .filter(|entry| !entry.prunable)
        .map(|entry| entry.path)
        .collect()
}

/// One worktree of `git worktree list --porcelain`.
#[derive(Debug)]
struct WorktreeEntry {
    path: PathBuf,
    /// Branch name with `refs/heads/` stripped; empty for a detached HEAD.
    branch: String,
    /// git reports this entry as prunable: the folder it names is gone, so
    /// the next prune (or [`forget_stale_worktree`]) drops the registration.
    prunable: bool,
    /// The owner locked the worktree (`git worktree lock`), so removing it
    /// needs `git worktree remove --force --force`.
    locked: bool,
}

/// Every worktree in `git worktree list --porcelain` output, main worktree
/// first. Detached-HEAD worktrees carry an empty branch.
///
/// `prunable [reason]` and `locked [reason]` each mark the entry above them;
/// either line may carry a reason after a space, and `locked` may stand bare.
fn parse_worktree_list(stdout: &str) -> Vec<WorktreeEntry> {
    parse_worktree_fields(stdout.lines())
}

/// [`parse_worktree_list`] over the output's fields: its lines, or the
/// NUL-separated fields of `-z`, where an empty field ends a record as a blank
/// line does.
fn parse_worktree_fields<'a>(fields: impl Iterator<Item = &'a str>) -> Vec<WorktreeEntry> {
    let mut entries: Vec<WorktreeEntry> = Vec::new();
    let mut current: Option<WorktreeEntry> = None;

    for line in fields {
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(entry) = current.take() {
                entries.push(entry);
            }
            current = Some(WorktreeEntry {
                path: PathBuf::from(path),
                branch: String::new(),
                prunable: false,
                locked: false,
            });
        } else if let Some(entry) = current.as_mut() {
            if let Some(branch_ref) = line.strip_prefix("branch ") {
                entry.branch = branch_ref.trim_start_matches("refs/heads/").to_string();
            } else if line == "prunable" || line.starts_with("prunable ") {
                entry.prunable = true;
            } else if line == "locked" || line.starts_with("locked ") {
                entry.locked = true;
            }
        }
    }
    if let Some(entry) = current {
        entries.push(entry);
    }
    entries
}

/// Path of the worktree that currently has `branch` checked out, main
/// worktree included. `None` when no worktree holds it (or git failed).
///
/// A branch checked out anywhere is undeletable, so the discard path uses
/// this to tell the session own worktree apart from any other holder before
/// it considers reaping. A prunable entry holds nothing: its folder is gone,
/// and the next [`worktree_add`] drops the registration.
pub async fn worktree_holding_branch(repo: &Path, branch: &str) -> Option<PathBuf> {
    let stdout = run_git(repo, &["worktree", "list", "--porcelain"])
        .await
        .ok()?;
    parse_worktree_list(&stdout)
        .into_iter()
        .find(|entry| !entry.prunable && entry.branch == branch)
        .map(|entry| entry.path)
}

/// Drop the worktree registrations for `branch` or `target_path` that git
/// already reports as prunable, so a folder deleted by hand stops counting as
/// a checkout of that branch.
///
/// Each stale entry is cleared with `git worktree remove --force <its path>`,
/// which unregisters exactly that entry and exits 0 when the folder is
/// already gone. A bare `git worktree prune` is never used here: it drops
/// every unlocked registration whose folder is unreachable at that moment,
/// including a healthy worktree on a detached drive or an unmapped share.
///
/// A failed removal is logged and not returned — the add that follows reports
/// git's own error for whatever is still in the way.
pub async fn forget_stale_worktree(
    repo: &Path,
    branch: &str,
    target_path: &Path,
) -> anyhow::Result<()> {
    let stdout = run_git(repo, &["worktree", "list", "--porcelain"]).await?;
    let target = crate::paths::normalize_path_key(&target_path.to_string_lossy());
    for entry in parse_worktree_list(&stdout) {
        let same_path = crate::paths::normalize_path_key(&entry.path.to_string_lossy()) == target;
        if entry.prunable && (entry.branch == branch || same_path) {
            let path = entry.path.to_string_lossy();
            match run_git(repo, &["worktree", "remove", "--force", &path]).await {
                Ok(_) => info!(
                    worktree = %path,
                    branch,
                    "forget_stale_worktree: dropped a stale worktree registration",
                ),
                Err(err) => warn!(
                    ?err,
                    worktree = %path,
                    branch,
                    "forget_stale_worktree: removing a stale worktree registration failed",
                ),
            }
        }
    }
    Ok(())
}

/// Whether `path` is one of `repo`'s worktrees (main worktree included),
/// compared the way session records compare paths. `false` when git fails,
/// so a caller never binds to a folder it could not vouch for.
pub async fn is_worktree_of(repo: &Path, path: &Path) -> bool {
    let stdout = match run_git(repo, &["worktree", "list", "--porcelain"]).await {
        Ok(stdout) => stdout,
        Err(err) => {
            warn!(?err, repo = %repo.display(), "is_worktree_of: listing worktrees failed");
            return false;
        }
    };
    let want = crate::paths::normalize_path_key(&path.to_string_lossy());
    parse_worktree_list(&stdout)
        .iter()
        .filter(|entry| !entry.prunable)
        .any(|entry| crate::paths::normalize_path_key(&entry.path.to_string_lossy()) == want)
}

/// Refuse a worktree folder that exists but isn't one of `repo`'s worktrees:
/// binding a session to it would run in another repo's checkout, and ending
/// that session would delete the folder.
pub async fn refuse_foreign_worktree_folder(
    repo: &Path,
    repo_name: &str,
    path: &Path,
) -> anyhow::Result<()> {
    if !path.exists() || is_worktree_of(repo, path).await {
        return Ok(());
    }
    warn!(
        repo = %repo.display(),
        folder = %path.display(),
        "refusing a worktree folder that isn't a worktree of this repo"
    );
    Err(anyhow!(
        "Can't use the worktree folder {}: it exists but isn't a worktree of {repo_name}. Remove it from Manage worktrees, or rename the repo or workspace.",
        path.display()
    ))
}

/// Error when `branch` names an existing remote-tracking ref (`origin/main`).
///
/// Creating a *local* branch by that name materializes `refs/heads/origin/main`
/// alongside `refs/remotes/origin/main`, after which every bare `origin/main`
/// reference is ambiguous. Callers that are about to create or check out a
/// branch run this first so the request fails loudly instead.
async fn ensure_not_remote_tracking(repo: &Path, branch: &str) -> anyhow::Result<()> {
    if full_ref_exists(repo, &format!("refs/remotes/{branch}")).await {
        return Err(anyhow!(
            "'{branch}' names a remote-tracking ref — pick a local branch name, or use '{branch}' as the base branch instead"
        ));
    }
    Ok(())
}

/// Add a worktree at `target_path` checking out `branch`. If `create_from_base`
/// is `Some(base)`, the branch is created off `base` first.
pub async fn worktree_add(
    repo: &Path,
    target_path: &Path,
    branch: &str,
    create_from_base: Option<&str>,
) -> anyhow::Result<()> {
    if create_from_base.is_some() {
        ensure_not_remote_tracking(repo, branch).await?;
    }
    // A worktree folder deleted by hand leaves its registration behind, and
    // git still reports its branch as checked out there. Clear just the stale
    // registrations that belong to this branch or this path.
    forget_stale_worktree(repo, branch, target_path).await?;
    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent).context("creating worktree parent dir")?;
    }
    let target_str = target_path.to_string_lossy();
    let mut args: Vec<&str> = vec!["worktree", "add"];
    if let Some(base) = create_from_base {
        args.extend_from_slice(&["-b", branch, &target_str, base]);
    } else {
        args.extend_from_slice(&[&target_str, branch]);
    }
    run_git(repo, &args).await.map(|_| ())
}

/// `git branch -D <branch>`. Used when recreating a worktree from a fresh
/// base: `worktree remove` leaves the branch behind, so re-adding with `-b`
/// would fail on "branch already exists". Errors when the branch is absent,
/// which callers treat as success.
pub async fn delete_branch(repo: &Path, branch: &str) -> anyhow::Result<()> {
    run_git(repo, &["branch", "-D", branch]).await.map(|_| ())
}

/// Whether the work on a branch already exists somewhere else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchMergeStatus {
    /// Every commit on the branch is carried by `into`, established `via`.
    Merged {
        into: String,
        via: protocol::MergeEvidence,
    },
    /// The branch introduces `unique_commits` patches no target carries,
    /// counted against whichever target it is closest to.
    Unmerged { unique_commits: u32 },
}

/// Measure `branch` against `targets` (highest-priority target first).
///
/// A target counts as carrying the branch when the branch tip is reachable
/// from it (`merge-base --is-ancestor`) or when `git cherry` finds no patch
/// the target is missing. The second test is what makes a cherry-picked,
/// rebased, or otherwise-rewritten land readable; a squash merge or a
/// conflict-edited pick still reads as unique, which errs on the safe side.
///
/// Targets whose git calls fail are skipped. Errors when `branch` does not
/// exist, when `targets` is empty, or when every target was skipped — none
/// of those support a keep-or-delete conclusion.
pub async fn branch_merge_status(
    repo: &Path,
    branch: &str,
    targets: &[String],
) -> anyhow::Result<BranchMergeStatus> {
    // `merge-base --is-ancestor` exits 1 for "not an ancestor" and 128 for a
    // bad ref, and `run_git` collapses both into `Err`. Verifying the refs up
    // front is what lets a later failure be read as the honest answer.
    if !full_ref_exists(repo, &format!("refs/heads/{branch}")).await {
        return Err(anyhow!(
            "branch {branch} does not exist in {}",
            repo.display()
        ));
    }

    let mut closest: Option<u32> = None;
    for target in targets {
        if run_git(repo, &["rev-parse", "--verify", "--quiet", target])
            .await
            .is_err()
        {
            debug!(
                branch,
                target, "branch_merge_status: skipping missing target"
            );
            continue;
        }
        if run_git(repo, &["merge-base", "--is-ancestor", branch, target])
            .await
            .is_ok()
        {
            return Ok(BranchMergeStatus::Merged {
                into: target.clone(),
                via: protocol::MergeEvidence::Ancestry,
            });
        }
        let stdout = match run_git(repo, &["cherry", target, branch]).await {
            Ok(stdout) => stdout,
            Err(err) => {
                debug!(?err, branch, target, "branch_merge_status: cherry failed");
                continue;
            }
        };
        // `git cherry` prints `+ <sha>` for a patch the target lacks and
        // `- <sha>` for one it already carries.
        let unique = u32::try_from(stdout.lines().filter(|l| l.starts_with('+')).count())
            .unwrap_or(u32::MAX);
        if unique == 0 {
            return Ok(BranchMergeStatus::Merged {
                into: target.clone(),
                via: protocol::MergeEvidence::PatchEquivalent,
            });
        }
        closest = Some(closest.map_or(unique, |best: u32| best.min(unique)));
    }

    closest.map_or_else(
        || {
            Err(anyhow!(
                "no usable merge target for branch {branch} among {targets:?}"
            ))
        },
        |unique_commits| Ok(BranchMergeStatus::Unmerged { unique_commits }),
    )
}

/// Abbreviated SHA of an arbitrary ref in `repo` — the branch-name
/// counterpart of [`head_short_sha`], for refs that aren't checked out
/// anywhere.
pub async fn ref_short_sha(repo: &Path, refname: &str) -> Option<String> {
    let stdout = run_git(repo, &["rev-parse", "--short", refname])
        .await
        .ok()?;
    let trimmed = stdout.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// How hard `git worktree remove` pushes when it meets a worktree it cannot
/// remove as-is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeRemoveForce {
    /// `--force`: removes a worktree with modifications, but git refuses one
    /// the owner locked.
    Plain,
    /// `--force --force`: also removes a locked worktree, dropping its lock.
    OverLock,
}

pub async fn worktree_remove(
    repo: &Path,
    target_path: &Path,
    force: WorktreeRemoveForce,
) -> anyhow::Result<()> {
    let target_str = target_path.to_string_lossy();
    let mut args: Vec<&str> = vec!["worktree", "remove", "--force"];
    if force == WorktreeRemoveForce::OverLock {
        args.push("--force");
    }
    args.push(&target_str);
    run_git(repo, &args).await.map(|_| ())
}

/// `git -C <repo> worktree prune`. Drops every unlocked
/// `.git/worktrees/<name>/` admin dir whose target on disk is unreachable
/// right now — a worktree on a detached drive or an unmapped share included —
/// so it runs only after a user-confirmed removal
/// ([`crate::worktree_cleanup`]), never on a spawn. A spawn clears just its
/// own stale registration with [`forget_stale_worktree`].
pub async fn worktree_prune(repo: &Path) -> anyhow::Result<()> {
    run_git(repo, &["worktree", "prune"]).await.map(|_| ())
}

pub async fn changed_files(worktree: &Path) -> anyhow::Result<Vec<String>> {
    let stdout = run_git(worktree, &["status", "--porcelain=1"]).await?;
    Ok(stdout
        .lines()
        .filter_map(|l| l.get(3..).map(str::trim).map(String::from))
        .filter(|l| !l.is_empty())
        .collect())
}

pub async fn is_clean(repo: &Path) -> anyhow::Result<bool> {
    Ok(changed_files(repo).await?.is_empty())
}

/// What an in-place checkout of `branch` would do right now, computed without
/// mutating the working tree. Drives the daemon's "confirm before touching a
/// dirty tree" prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InPlaceCheckout {
    /// Already on `branch`; switching is a no-op.
    SameBranch,
    /// On a different branch with a clean tree; safe to switch.
    Clean,
    /// On a different branch with `count` uncommitted changes a switch would
    /// touch.
    Dirty { count: usize },
}

/// Classify an in-place checkout of `branch` without changing anything.
pub async fn in_place_checkout_preflight(
    repo: &Path,
    branch: &str,
) -> anyhow::Result<InPlaceCheckout> {
    if current_branch(repo).await.ok().flatten().as_deref() == Some(branch) {
        return Ok(InPlaceCheckout::SameBranch);
    }
    let changed = changed_files(repo).await?;
    if changed.is_empty() {
        Ok(InPlaceCheckout::Clean)
    } else {
        Ok(InPlaceCheckout::Dirty {
            count: changed.len(),
        })
    }
}

/// Check out `branch` directly in `repo`'s working tree (no worktree),
/// creating it from `create_from_base` if it doesn't exist.
///
/// Same-branch fast path: when the repo's current branch already equals
/// `branch`, this is a no-op and returns Ok without running any git command
/// or checking cleanliness — spawning against the branch you're already on
/// must never touch the working tree, even when it has uncommitted changes.
///
/// Otherwise `strategy` governs a dirty tree:
/// - `None`: refuse if the tree is dirty. The daemon pre-checks via
///   [`in_place_checkout_preflight`] and prompts, so this is the safety
///   backstop (and the behavior for non-interactive callers like presets).
/// - `Some(Carry)`: `git checkout`, carrying uncommitted changes across (git
///   refuses if they would conflict with the target).
/// - `Some(Stash)`: stash (including untracked), switch, and leave the stash.
/// - `Some(Unknown)`: treated as `None`.
pub async fn checkout_in_place(
    repo: &Path,
    branch: &str,
    create_from_base: Option<&str>,
    strategy: Option<protocol::CheckoutStrategy>,
) -> anyhow::Result<()> {
    if current_branch(repo).await.ok().flatten().as_deref() == Some(branch) {
        return Ok(());
    }
    ensure_not_remote_tracking(repo, branch).await?;
    let carry = matches!(strategy, Some(protocol::CheckoutStrategy::Carry));
    let stash = matches!(strategy, Some(protocol::CheckoutStrategy::Stash));
    if !carry && !stash && !is_clean(repo).await? {
        return Err(anyhow!(
            "{} has uncommitted changes; switching to '{branch}' would touch them — commit or stash first, or use a worktree",
            repo.display()
        ));
    }
    if stash {
        let message = format!("rustling-tulip: switching to {branch}");
        run_git(
            repo,
            &["stash", "push", "--include-untracked", "-m", &message],
        )
        .await
        .context("stashing changes before in-place switch")?;
    }
    // "Exists" must mean the *local* branch exists. `rev-parse --verify`
    // would DWIM the name onto a tag or remote-tracking ref and report
    // success, sending the checkout below to a detached HEAD.
    let branch_exists = full_ref_exists(repo, &format!("refs/heads/{branch}")).await;
    if branch_exists {
        run_git(repo, &["checkout", branch]).await.map(|_| ())
    } else {
        let base = create_from_base.unwrap_or("HEAD");
        run_git(repo, &["checkout", "-b", branch, base])
            .await
            .map(|_| ())
    }
}

/// Convert a branch name into a filesystem-safe slug by replacing path
/// separators. `feature/foo` → `feature-foo`. Pure helper; no allocation
/// other than the resulting `String`.
fn branch_slug(branch: &str) -> String {
    branch
        .chars()
        .map(|c| if c == '/' || c == '\\' { '-' } else { c })
        .collect()
}

/// Comparison key of one path component: case-folded on Windows, where
/// `\\Srv\Share` and `\\srv\share` name the same place.
fn component_key(component: &Component) -> String {
    let text = component.as_os_str().to_string_lossy();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

/// `path` with the leading components that match `prefix` (compared with
/// [`component_key`]) removed, or `None` when `prefix` isn't a prefix of it.
fn strip_path_prefix(path: &Path, prefix: &Path) -> Option<PathBuf> {
    let mut rest = path.components();
    for want in prefix.components() {
        let got = rest.next()?;
        if component_key(&got) != component_key(&want) {
            return None;
        }
    }
    Some(rest.as_path().to_path_buf())
}

/// Longest common path-component prefix of `paths`, compared with
/// [`component_key`]. Empty if there's no shared prefix (e.g. cross-drive on
/// Windows: `X:\…` vs `Y:\…`).
fn common_path_prefix(paths: &[PathBuf]) -> PathBuf {
    let Some((first, rest)) = paths.split_first() else {
        return PathBuf::new();
    };
    let mut prefix: Vec<Component> = first.components().collect();
    for path in rest {
        let other: Vec<Component> = path.components().collect();
        let common_len = prefix
            .iter()
            .zip(other.iter())
            .take_while(|(a, b)| component_key(a) == component_key(b))
            .count();
        prefix.truncate(common_len);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.iter().collect()
}

/// Sanitize an anchor path into a relative `PathBuf` suitable for joining
/// under a worktrees root. Splits on both forward and back slashes, strips
/// `:` from each component (so drive letters `X:` become `X`), and drops
/// empty components. UNC prefixes (`\\server\share`) collapse to
/// `server/share` — acceptable lossy form for a rare case.
fn sanitize_anchor(anchor: &Path) -> PathBuf {
    let s = anchor.to_string_lossy();
    let mut out = PathBuf::new();
    for segment in s.split(['/', '\\']) {
        let cleaned: String = segment.chars().filter(|c| *c != ':').collect();
        if !cleaned.is_empty() {
            out.push(&cleaned);
        }
    }
    out
}

/// Windows device names a file or folder may not take, even with an
/// extension (`con.txt` is as reserved as `con`).
const RESERVED_DEVICE_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Folder-safe slug of a repo or workspace name, used as the worktree group's
/// folder name (`wt.<branch>/<slug>`).
///
/// Lowercases, keeps letters and digits (any script) and `.`, `_`, `-`,
/// turns everything else (spaces, characters Windows forbids in a file name,
/// control characters) into `-`, collapses runs of `-`, and trims `-`, `.`
/// and spaces from both ends. A leading `wt.` becomes `wt-`, so a group
/// folder never looks like a `wt.<branch>` folder. A Windows device name
/// (`con`, `aux.txt`, …) gets `_` after its base name so the folder can be
/// created; an empty result is `unnamed`. Repos and workspaces share this
/// namespace, so two entries never map to one folder.
pub fn name_slug(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    for c in name.chars().flat_map(char::to_lowercase) {
        let mapped = if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
            c
        } else {
            '-'
        };
        if mapped == '-' && slug.ends_with('-') {
            continue;
        }
        slug.push(mapped);
    }
    let trimmed = slug.trim_matches(['-', '.', ' ']);
    if trimmed.is_empty() {
        return "unnamed".to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("wt.") {
        return format!("wt-{rest}");
    }
    let (base, rest) = trimmed.split_at(trimmed.find('.').unwrap_or(trimmed.len()));
    if RESERVED_DEVICE_NAMES.contains(&base) {
        return format!("{base}_{rest}");
    }
    trimmed.to_string()
}

/// The group folder a repo's or workspace's worktrees for `branch` live in:
/// `<worktrees_root>/wt.<branch-slug>/<name-slug>`.
pub fn group_dir(worktrees_root: &Path, branch: &str, name: &str) -> PathBuf {
    worktrees_root
        .join(format!("wt.{}", branch_slug(branch)))
        .join(name_slug(name))
}

/// Worktree path of a single-repo session on `branch`: the group folder
/// itself, `<worktrees_root>/wt.<branch-slug>/<repo-name-slug>`.
pub fn single_worktree_path(worktrees_root: &Path, branch: &str, repo_name: &str) -> PathBuf {
    group_dir(worktrees_root, branch, repo_name)
}

/// What a worktree group folder is named after: a single repo or a
/// workspace. Serialized lowercase into the group's marker file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupKind {
    Repo,
    Workspace,
}

/// Worktree paths for `members` of the group `name` on `branch`: the group
/// folder itself for a repo, [`workspace_worktree_paths`] for a workspace.
pub fn group_worktree_paths(
    worktrees_root: &Path,
    kind: GroupKind,
    name: &str,
    members: &[&Path],
    branch: &str,
) -> Vec<PathBuf> {
    match kind {
        GroupKind::Repo => members
            .iter()
            .map(|_| single_worktree_path(worktrees_root, branch, name))
            .collect(),
        GroupKind::Workspace => workspace_worktree_paths(worktrees_root, members, branch, name),
    }
}

/// Case-folded drive of `path` (`x:`, `\\server\share`), or `None` for a
/// path with no prefix (every Unix path). Members sharing a key share a drive.
fn drive_key(path: &Path) -> Option<String> {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => {
            Some(prefix.as_os_str().to_string_lossy().to_lowercase())
        }
        _ => None,
    }
}

/// Build workspace worktree paths under `worktrees_root` aligned with
/// `member_repos`.
///
/// Every member goes under the workspace's group folder
/// `<worktrees_root>/wt.<branch-slug>/<workspace-name-slug>/`. Members on the
/// drive of `member_repos[0]` sit at their offset from the anchor: the common
/// path-component prefix of those members' *parent* directories (parents, so
/// a member that is an ancestor of another still gets a folder of its own).
/// The offsets mirror source space, so inter-member relative paths
/// (`../repo2`) still resolve between worktrees.
///
/// Members on another drive are anchored the same way among themselves and
/// go under `<group>/<sanitized-anchor-of-that-drive>/<offset>`; relative
/// paths across drives cannot be preserved anyway. That folder's first
/// segment is suffixed `-2`, `-3`, … as far as needed so it never equals a
/// primary-drive worktree's path or contains one.
pub fn workspace_worktree_paths(
    worktrees_root: &Path,
    member_repos: &[&Path],
    branch: &str,
    workspace_name: &str,
) -> Vec<PathBuf> {
    let Some(first) = member_repos.first() else {
        return Vec::new();
    };
    let group = group_dir(worktrees_root, branch, workspace_name);
    let primary = drive_key(first);

    let parent_of = |p: &Path| {
        p.parent()
            .map_or_else(|| p.to_path_buf(), Path::to_path_buf)
    };
    let mut anchors: HashMap<Option<String>, PathBuf> = HashMap::new();
    for member in member_repos {
        let key = drive_key(member);
        if anchors.contains_key(&key) {
            continue;
        }
        let parents: Vec<PathBuf> = member_repos
            .iter()
            .filter(|m| drive_key(m) == key)
            .map(|m| parent_of(m))
            .collect();
        let mut anchor = common_path_prefix(&parents);
        if anchor.as_os_str().is_empty() {
            anchor = parent_of(member);
        }
        anchors.insert(key, anchor);
    }

    let mut used: HashSet<String> = HashSet::new();
    let mut slots: Vec<Option<PathBuf>> = vec![None; member_repos.len()];

    // The primary drive's members first: they take the group folder itself,
    // and their paths decide which folder another drive may use.
    for (i, member) in member_repos.iter().enumerate() {
        if drive_key(member) != primary {
            continue;
        }
        let anchor = anchors
            .get(&primary)
            .map_or_else(PathBuf::new, Clone::clone);
        let path = member_worktree_path(member, &group, &anchor, &used);
        used.insert(crate::paths::normalize_path_key(&path.to_string_lossy()));
        slots[i] = Some(path);
    }
    let primary_paths: Vec<PathBuf> = slots.iter().flatten().cloned().collect();

    for key in other_drive_keys(member_repos, primary.as_deref()) {
        let anchor = anchors.get(&key).map_or_else(PathBuf::new, Clone::clone);
        let base = other_drive_base(&group, &anchor, &primary_paths);
        for (i, member) in member_repos.iter().enumerate() {
            if drive_key(member) != key {
                continue;
            }
            let path = member_worktree_path(member, &base, &anchor, &used);
            used.insert(crate::paths::normalize_path_key(&path.to_string_lossy()));
            slots[i] = Some(path);
        }
    }
    slots.into_iter().flatten().collect()
}

/// One member's worktree path: `base` joined with the member's offset from
/// `anchor`, or a suffixed leaf when the member is its own anchor.
fn member_worktree_path(
    member: &Path,
    base: &Path,
    anchor: &Path,
    used: &HashSet<String>,
) -> PathBuf {
    match strip_path_prefix(member, anchor) {
        Some(rel) if !rel.as_os_str().is_empty() => base.join(rel),
        // The member is its own anchor (a filesystem root): name it after
        // its leaf, suffixed when another member already took that name.
        _ => unused_leaf_path(base, &leaf_name(member), used),
    }
}

/// The drives other than `primary`, in the order their first member appears.
fn other_drive_keys(member_repos: &[&Path], primary: Option<&str>) -> Vec<Option<String>> {
    let mut keys: Vec<Option<String>> = Vec::new();
    for member in member_repos {
        let key = drive_key(member);
        if primary == key.as_deref() || keys.contains(&key) {
            continue;
        }
        keys.push(key);
    }
    keys
}

/// The folder an other-drive member's group sits under: the anchor's first
/// sanitized segment, suffixed `-2`, `-3`, … until no primary-drive worktree
/// is that folder or sits below it. Without this, an other-drive member whose
/// offset starts with a primary member's leaf would land on top of it.
fn other_drive_base(group: &Path, anchor: &Path, primary_paths: &[PathBuf]) -> PathBuf {
    let sanitized = sanitize_anchor(anchor);
    let mut parts: Vec<String> = sanitized
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let Some(head) = parts.first().cloned() else {
        return group.to_path_buf();
    };
    let mut n = 1usize;
    loop {
        parts[0] = if n == 1 {
            head.clone()
        } else {
            format!("{head}-{n}")
        };
        let base = parts
            .iter()
            .fold(group.to_path_buf(), |acc, part| acc.join(part));
        if !primary_paths.iter().any(|p| is_at_or_under(p, &base)) {
            return base;
        }
        n += 1;
    }
}

/// Whether `path` is `base` or sits below it, compared the way session paths
/// are (case-folded, forward slashes).
fn is_at_or_under(path: &Path, base: &Path) -> bool {
    let path = crate::paths::normalize_path_key(&path.to_string_lossy());
    let base = crate::paths::normalize_path_key(&base.to_string_lossy());
    path == base || path.starts_with(&format!("{base}/"))
}

/// The folder name a member falls back to when it has no offset: its leaf,
/// or `repo` for a filesystem root.
fn leaf_name(member: &Path) -> String {
    member
        .file_name()
        .map_or_else(|| "repo".to_string(), |n| n.to_string_lossy().into_owned())
}

/// `base/<leaf>`, or `base/<leaf>-2`, `-3`, … when that path is in `used`.
fn unused_leaf_path(base: &Path, leaf: &str, used: &HashSet<String>) -> PathBuf {
    let taken = |p: &Path| used.contains(&crate::paths::normalize_path_key(&p.to_string_lossy()));
    let mut path = base.join(leaf);
    let mut n = 2;
    while taken(&path) {
        path = base.join(format!("{leaf}-{n}"));
        n += 1;
    }
    path
}

/// Where a spawn of `repo` onto `branch` puts its worktree: the worktree that
/// already holds `branch`, when it is a directory under `worktrees_root`
/// (whatever layout created it: an older one, or a workspace since renamed),
/// otherwise `derived`.
///
/// The existing worktree is returned in the normalized form session records
/// use, so in-use checks match it.
pub async fn existing_or_derived_worktree(
    repo: &Path,
    worktrees_root: &Path,
    branch: &str,
    derived: PathBuf,
) -> PathBuf {
    let Some(held) = worktree_holding_branch(repo, branch).await else {
        return derived;
    };
    if !path_is_under(&held, worktrees_root) {
        return derived;
    }
    match crate::paths::resolve_existing_dir(&held.to_string_lossy()) {
        Ok(existing) => {
            debug!(
                branch,
                worktree = %existing.display(),
                "reusing the worktree that already holds the branch"
            );
            existing
        }
        Err(err) => {
            debug!(?err, branch, held = %held.display(), "branch holder is gone; deriving a new path");
            derived
        }
    }
}

/// Whether `path` lies strictly below `root`, compared the way session
/// records compare paths (case- and separator-insensitive on Windows) and
/// after resolving both, so a path git reports canonicalised (`/tmp` is
/// `/private/tmp` on macOS) is still under a root named by its other
/// spelling. A path that cannot be resolved compares as given.
fn path_is_under(path: &Path, root: &Path) -> bool {
    let path = crate::paths::normalize_path_key(&resolved_path(path).to_string_lossy());
    let root = crate::paths::normalize_path_key(&resolved_path(root).to_string_lossy());
    path.strip_prefix(&root)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// `path` canonicalised when it exists, else as given.
#[cfg(not(windows))]
fn resolved_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `path` as stored, its 8.3 short names expanded: Windows compares the
/// spelling it was given otherwise.
#[cfg(windows)]
fn resolved_path(path: &Path) -> PathBuf {
    daemon_client::long_path::long_path(path).into_owned()
}

/// The folder the `.git` gitfile inside `worktree` names, as written: the whole file, trimmed, must start with
/// `gitdir:`, and the rest of it, trimmed, is the path. `None` when there is no such file or it does not start so.
fn gitfile_dir(worktree: &Path) -> Option<PathBuf> {
    let contents = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let raw = contents.trim().strip_prefix("gitdir:")?.trim();
    Some(PathBuf::from(raw))
}

/// The largest admin file (`commondir`, `gitdir`) a linked worktree's gitdir is trusted to hold.
const ADMIN_FILE_MAX: u64 = 64 * 1024;

/// The text of the admin file `path` in a worktree's gitdir, trimmed: `None` when it is missing, a symbolic link, not
/// a regular file, over [`ADMIN_FILE_MAX`] or not text.
fn admin_file(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > ADMIN_FILE_MAX {
        return None;
    }
    Some(std::fs::read_to_string(path).ok()?.trim().to_owned())
}

/// Where a folder sits in git, read from what is on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FolderRepo {
    /// A linked worktree ([`linked_worktree_root`]); the path is the root its trust is keyed to: the main repo's root,
    /// or the common dir itself when that is not named `.git` (a bare repo, a separate git dir, a submodule's).
    LinkedWorktree(PathBuf),
    /// No `.git` of its own inside a repo; the path is the nearest enclosing folder that has one.
    Inside(PathBuf),
    /// Anything else: a repo root with a `.git` folder, a submodule checkout, a gitfile that fails the linked worktree
    /// checks, or a folder in no repo.
    Other,
}

/// Where `folder` sits in git ([`FolderRepo`]), found by stat and the gitfile alone, with no git process: the enclosing
/// repo is the nearest parent holding a `.git` entry, the walk ending at the filesystem root.
pub(crate) fn folder_repo(folder: &Path) -> FolderRepo {
    let dot_git = folder.join(".git");
    if dot_git.is_file() {
        return linked_worktree_root(folder).map_or(FolderRepo::Other, FolderRepo::LinkedWorktree);
    }
    if dot_git.exists() {
        return FolderRepo::Other;
    }
    folder
        .ancestors()
        .skip(1)
        .find(|parent| parent.join(".git").exists())
        .map_or(FolderRepo::Other, |root| {
            FolderRepo::Inside(root.to_path_buf())
        })
}

/// The root a linked worktree at `worktree` keys its trust to, read as the agent reads it: the gitfile's gitdir resolved
/// against `worktree`, the gitdir's `commondir` ([`admin_file`]) resolved against the gitdir, the gitdir's parent
/// spelled exactly `<common>/worktrees` (compared without reading the disk, so neither a case difference nor a link
/// passes), and its own `gitdir` file's real path `<real worktree>/.git`. The root is the common dir's parent when
/// the common dir is named `.git`, else the common dir itself unless it holds a `.git` of its own. `None` when any
/// of that fails.
fn linked_worktree_root(worktree: &Path) -> Option<PathBuf> {
    let gitdir = lexical(&worktree.join(gitfile_dir(worktree)?));
    let common = lexical(&gitdir.join(admin_file(&gitdir.join("commondir"))?));
    if lexical(gitdir.parent()?) != common.join("worktrees") {
        return None;
    }
    let back = std::fs::canonicalize(gitdir.join(admin_file(&gitdir.join("gitdir"))?)).ok()?;
    if back != std::fs::canonicalize(worktree).ok()?.join(".git") {
        return None;
    }
    if common.file_name() == Some(".git".as_ref()) {
        return common.parent().map(Path::to_path_buf);
    }
    (!common.join(".git").exists()).then_some(common)
}

/// `path` with its `.` components dropped and each `..` taking off the component before it, without reading the disk.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Whether `a` and `b` both exist and name the same file or folder.
#[cfg(test)]
fn same_path(a: &Path, b: &Path) -> bool {
    matches!(
        (std::fs::canonicalize(a), std::fs::canonicalize(b)),
        (Ok(a), Ok(b)) if a == b
    )
}

/// Read the `.git` gitfile inside `worktree` and derive the originating
/// repo's working-tree path. Returns `None` if the file is missing,
/// malformed, or points to a path that no longer exists.
pub(crate) fn repo_path_for_worktree(worktree: &Path) -> Option<PathBuf> {
    let gitdir = gitfile_dir(worktree)?;
    // <repo>/.git/worktrees/<wt-name>  →  pop wt-name, pop worktrees, pop .git
    let repo_dot_git = gitdir.parent()?.parent()?;
    let repo = repo_dot_git.parent()?.to_path_buf();
    repo.exists().then_some(repo)
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests assert preconditions with expect")]
mod tests {
    use super::*;

    /// A scratch folder under the temp dir, private to this process and case,
    /// removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(case: &str) -> Self {
            let root = std::env::temp_dir().join(format!("rt-git-{case}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("the scratch folder is created");
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn repo_path_for_worktree_resolves_a_gitfile_worktree() {
        let scratch = Scratch::new("gitfile");
        let repo = scratch.0.join("repo");
        let gitdir = repo.join(".git").join("worktrees").join("wt");
        std::fs::create_dir_all(&gitdir).expect("the worktree's gitdir is created");
        let worktree = scratch.0.join("wt");
        std::fs::create_dir_all(&worktree).expect("the worktree is created");
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .expect("the gitfile is written");
        assert_eq!(repo_path_for_worktree(&worktree), Some(repo));
    }

    #[test]
    fn repo_path_for_worktree_is_none_for_a_plain_checkout() {
        let scratch = Scratch::new("plain");
        let checkout = scratch.0.join("plain");
        std::fs::create_dir_all(checkout.join(".git")).expect("the .git folder is created");
        assert_eq!(repo_path_for_worktree(&checkout), None);
    }

    /// Runs `git` with `args` in `dir`, with a fixed identity and no signing, failing the test on an error.
    fn run_git_in(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args([
                "-c",
                "init.defaultBranch=main",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A repo at `<scratch>/<name>` with one empty commit.
    fn committed_repo(scratch: &Scratch, name: &str) -> PathBuf {
        let repo = scratch.0.join(name);
        std::fs::create_dir_all(&repo).expect("the repo folder is created");
        run_git_in(&repo, &["init", "-q"]);
        run_git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        repo
    }

    /// Whether `folder` is a linked worktree keyed to the same folder as `root`.
    fn keyed_to(folder: &Path, root: &Path) -> bool {
        matches!(folder_repo(folder), FolderRepo::LinkedWorktree(found) if same_path(&found, root))
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn folder_repo_keys_a_linked_worktree_to_its_main_repo() {
        let scratch = Scratch::new("fr-linked");
        let main = committed_repo(&scratch, "main");
        let worktree = scratch.0.join("f");
        run_git_in(
            &main,
            &["worktree", "add", "-q", "-b", "f", &text(&worktree)],
        );
        assert!(keyed_to(&worktree, &main), "{:?}", folder_repo(&worktree));
    }

    #[test]
    fn folder_repo_keys_a_bare_repos_worktree_to_the_bare_repo() {
        let scratch = Scratch::new("fr-bare");
        let source = committed_repo(&scratch, "src");
        let bare = scratch.0.join("proj.git");
        run_git_in(
            &scratch.0,
            &["clone", "-q", "--bare", &text(&source), &text(&bare)],
        );
        let worktree = scratch.0.join("f");
        run_git_in(
            &bare,
            &["worktree", "add", "-q", "-b", "f", &text(&worktree)],
        );
        assert!(keyed_to(&worktree, &bare), "{:?}", folder_repo(&worktree));
    }

    #[test]
    fn folder_repo_keys_a_separate_git_dirs_worktree_to_the_common_dir() {
        let scratch = Scratch::new("fr-separate");
        let common = scratch.0.join("gitdirs").join("proj");
        let checkout = scratch.0.join("proj");
        std::fs::create_dir_all(scratch.0.join("gitdirs")).expect("the git dirs folder is created");
        run_git_in(
            &scratch.0,
            &[
                "init",
                "-q",
                "--separate-git-dir",
                &text(&common),
                &text(&checkout),
            ],
        );
        run_git_in(&checkout, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let worktree = scratch.0.join("f");
        run_git_in(
            &checkout,
            &["worktree", "add", "-q", "-b", "f", &text(&worktree)],
        );
        assert!(keyed_to(&worktree, &common), "{:?}", folder_repo(&worktree));
    }

    /// A superproject at `<scratch>/super` with the submodule `m`, its checkout returned.
    fn submodule(scratch: &Scratch) -> (PathBuf, PathBuf) {
        let source = committed_repo(scratch, "subsrc");
        let superproject = committed_repo(scratch, "super");
        run_git_in(
            &superproject,
            &["submodule", "add", "-q", &text(&source), "m"],
        );
        (superproject.clone(), superproject.join("m"))
    }

    #[test]
    fn folder_repo_keys_a_submodules_worktree_to_its_common_dir() {
        let scratch = Scratch::new("fr-submodule-wt");
        let (superproject, checkout) = submodule(&scratch);
        let worktree = scratch.0.join("f");
        run_git_in(
            &checkout,
            &["worktree", "add", "-q", "-b", "f", &text(&worktree)],
        );
        let common = superproject.join(".git").join("modules").join("m");
        assert!(keyed_to(&worktree, &common), "{:?}", folder_repo(&worktree));
    }

    #[test]
    fn folder_repo_resolves_a_relative_gitdir_against_the_worktree() {
        let scratch = Scratch::new("fr-relative");
        let main = committed_repo(&scratch, "main");
        let worktree = scratch.0.join("f");
        run_git_in(
            &main,
            &["worktree", "add", "-q", "-b", "f", &text(&worktree)],
        );
        std::fs::write(worktree.join(".git"), "gitdir: ../main/.git/worktrees/f\n")
            .expect("the gitfile is rewritten");
        assert!(keyed_to(&worktree, &main), "{:?}", folder_repo(&worktree));
    }

    #[test]
    fn folder_repo_refuses_a_gitdir_whose_backlink_names_another_worktree() {
        let scratch = Scratch::new("fr-backlink");
        let main = committed_repo(&scratch, "main");
        let worktree = scratch.0.join("f");
        run_git_in(
            &main,
            &["worktree", "add", "-q", "-b", "f", &text(&worktree)],
        );
        let elsewhere = scratch.0.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("the other folder is created");
        std::fs::write(elsewhere.join(".git"), "").expect("the other gitfile is written");
        let backlink = main.join(".git").join("worktrees").join("f").join("gitdir");
        std::fs::write(&backlink, format!("{}\n", text(&elsewhere.join(".git"))))
            .expect("the backlink is rewritten");
        assert_eq!(folder_repo(&worktree), FolderRepo::Other);
    }

    #[test]
    fn folder_repo_leaves_a_submodule_checkout_as_other() {
        let scratch = Scratch::new("fr-submodule");
        let (_, checkout) = submodule(&scratch);
        assert_eq!(folder_repo(&checkout), FolderRepo::Other);
    }

    /// A linked worktree at `<scratch>/f` built by hand, its gitdir `<scratch>/<common>/<worktrees>/f` with a
    /// `commondir` of `../..` and a backlink to `<scratch>/f/.git`; returns the worktree, its gitdir and the common dir.
    fn hand_worktree(
        scratch: &Scratch,
        common: &str,
        worktrees: &str,
    ) -> (PathBuf, PathBuf, PathBuf) {
        let common = scratch.0.join(common);
        let gitdir = common.join(worktrees).join("f");
        std::fs::create_dir_all(&gitdir).expect("the gitdir is created");
        let worktree = scratch.0.join("f");
        std::fs::create_dir_all(&worktree).expect("the worktree is created");
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", text(&gitdir)),
        )
        .expect("the gitfile is written");
        std::fs::write(gitdir.join("commondir"), "../..\n").expect("the commondir is written");
        std::fs::write(
            gitdir.join("gitdir"),
            format!("{}\n", text(&worktree.join(".git"))),
        )
        .expect("the backlink is written");
        (worktree, gitdir, common)
    }

    #[test]
    fn folder_repo_refuses_a_common_dir_not_named_git_that_holds_a_git() {
        let scratch = Scratch::new("fr-common-holds-git");
        let (worktree, _, common) = hand_worktree(&scratch, "proj", "worktrees");
        assert!(keyed_to(&worktree, &common), "{:?}", folder_repo(&worktree));
        std::fs::create_dir_all(common.join(".git")).expect("the inner .git is created");
        assert_eq!(folder_repo(&worktree), FolderRepo::Other);
    }

    #[test]
    fn folder_repo_refuses_a_worktrees_folder_spelled_in_another_case() {
        let scratch = Scratch::new("fr-case");
        let (worktree, _, _) = hand_worktree(&scratch, "main/.git", "Worktrees");
        assert_eq!(folder_repo(&worktree), FolderRepo::Other);
    }

    #[test]
    fn folder_repo_takes_a_gitfile_only_when_its_whole_text_starts_with_gitdir() {
        let scratch = Scratch::new("fr-gitfile");
        let (worktree, gitdir, common) = hand_worktree(&scratch, "proj", "worktrees");
        let gitfile = worktree.join(".git");
        std::fs::write(&gitfile, format!("gitdir: {}\nextra\n", text(&gitdir))).expect("rewrite");
        assert_eq!(folder_repo(&worktree), FolderRepo::Other);
        std::fs::write(&gitfile, format!("extra\ngitdir: {}\n", text(&gitdir))).expect("rewrite");
        assert_eq!(folder_repo(&worktree), FolderRepo::Other);
        std::fs::write(&gitfile, format!("\n  gitdir: {}  \n\n", text(&gitdir))).expect("rewrite");
        assert!(keyed_to(&worktree, &common), "{:?}", folder_repo(&worktree));
    }

    #[test]
    fn folder_repo_refuses_an_admin_file_over_64_kib() {
        for name in ["commondir", "gitdir"] {
            let scratch = Scratch::new(&format!("fr-big-{name}"));
            let (worktree, gitdir, common) = hand_worktree(&scratch, "proj", "worktrees");
            assert!(
                keyed_to(&worktree, &common),
                "{name}: {:?}",
                folder_repo(&worktree)
            );
            let admin = gitdir.join(name);
            let mut body = std::fs::read_to_string(&admin).expect("read the admin file");
            body.push_str(&" ".repeat(65 * 1024));
            std::fs::write(&admin, body).expect("grow the admin file");
            assert_eq!(folder_repo(&worktree), FolderRepo::Other, "{name}");
        }
    }

    #[test]
    fn folder_repo_refuses_an_admin_file_that_is_a_folder() {
        for name in ["commondir", "gitdir"] {
            let scratch = Scratch::new(&format!("fr-dir-{name}"));
            let (worktree, gitdir, _) = hand_worktree(&scratch, "proj", "worktrees");
            let admin = gitdir.join(name);
            std::fs::remove_file(&admin).expect("remove the admin file");
            std::fs::create_dir_all(&admin).expect("a folder in its place");
            assert_eq!(folder_repo(&worktree), FolderRepo::Other, "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn folder_repo_refuses_an_admin_file_that_is_a_symlink() {
        for name in ["commondir", "gitdir"] {
            let scratch = Scratch::new(&format!("fr-link-{name}"));
            let (worktree, gitdir, _) = hand_worktree(&scratch, "proj", "worktrees");
            let admin = gitdir.join(name);
            let target = scratch.0.join(format!("{name}-target"));
            std::fs::rename(&admin, &target).expect("move the admin file aside");
            std::os::unix::fs::symlink(&target, &admin).expect("link the admin file");
            assert_eq!(folder_repo(&worktree), FolderRepo::Other, "{name}");
        }
    }

    fn paths(strs: &[&str]) -> Vec<PathBuf> {
        strs.iter().map(PathBuf::from).collect()
    }

    fn refs(paths: &[PathBuf]) -> Vec<&Path> {
        paths.iter().map(PathBuf::as_path).collect()
    }

    #[test]
    fn parse_ahead_behind_reads_left_then_right() {
        // `rev-list --left-right --count A...B` emits "<left-only>\t<right-only>".
        assert_eq!(parse_ahead_behind("0\t273\n"), Some((0, 273)));
        assert_eq!(parse_ahead_behind("4\t0\n"), Some((4, 0)));
        assert_eq!(parse_ahead_behind("12 7"), Some((12, 7)));
    }

    #[test]
    fn parse_ahead_behind_rejects_malformed_output() {
        assert_eq!(parse_ahead_behind(""), None);
        assert_eq!(parse_ahead_behind("5"), None);
        assert_eq!(parse_ahead_behind("fatal: bad revision\n"), None);
        assert_eq!(parse_ahead_behind("-1\t2"), None);
    }

    #[test]
    fn branch_slug_replaces_separators() {
        assert_eq!(branch_slug("feature/foo"), "feature-foo");
        assert_eq!(branch_slug(r"feature\bar"), "feature-bar");
        assert_eq!(branch_slug("plain"), "plain");
    }

    #[test]
    fn sanitize_anchor_strips_drive_colons_and_empty_components() {
        // Drive letter form.
        assert_eq!(
            sanitize_anchor(Path::new("X:/dev")),
            PathBuf::from("X").join("dev")
        );
        // Unix absolute.
        assert_eq!(
            sanitize_anchor(Path::new("/home/u")),
            PathBuf::from("home").join("u")
        );
        // Mixed separators with empty leading components.
        assert_eq!(
            sanitize_anchor(Path::new(r"\\server\share\dir")),
            PathBuf::from("server").join("share").join("dir")
        );
    }

    #[test]
    fn name_slug_lowercases_and_dashes() {
        assert_eq!(name_slug("My Shop"), "my-shop");
        assert_eq!(name_slug("API_v2.core"), "api_v2.core");
        assert_eq!(name_slug("a  /  b"), "a-b");
        assert_eq!(name_slug("Café Bar"), "café-bar");
    }

    #[test]
    fn name_slug_keeps_unicode_letters() {
        assert_eq!(name_slug("数据 工具"), "数据-工具");
        assert_eq!(name_slug("ÉCOLE"), "école");
        assert_eq!(name_slug("Ünï\u{7}cödé"), "ünï-cödé");
    }

    #[test]
    fn name_slug_never_starts_with_wt_dot() {
        assert_eq!(name_slug("wt.tools"), "wt-tools");
        assert_eq!(name_slug("WT.Main"), "wt-main");
        assert_eq!(name_slug("wt"), "wt");
    }

    #[cfg(windows)]
    #[test]
    fn unc_share_case_differences_share_an_anchor() {
        let root = PathBuf::from(r"C:\wt");
        let members = paths(&[r"\\Srv\Share\src\apps\web", r"\\srv\share\src\libs\core"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "main", "ws");
        assert_eq!(
            got,
            vec![
                PathBuf::from(r"C:\wt\wt.main\ws\apps\web"),
                PathBuf::from(r"C:\wt\wt.main\ws\libs\core"),
            ]
        );
    }

    #[test]
    fn leaf_fallback_members_with_one_name_get_distinct_paths() {
        // A filesystem root is its own anchor, so it falls back to a leaf
        // name; the same root listed three times must not share one folder.
        let root_dir = if cfg!(windows) { r"C:\" } else { "/" };
        let root = PathBuf::from(if cfg!(windows) { r"C:\wt" } else { "/wt" });
        let members = paths(&[root_dir, root_dir, root_dir]);
        let got = workspace_worktree_paths(&root, &refs(&members), "main", "ws");
        let group = root.join("wt.main").join("ws");
        assert_eq!(
            got,
            vec![
                group.join("repo"),
                group.join("repo-2"),
                group.join("repo-3"),
            ]
        );
    }

    #[test]
    fn name_slug_strips_illegal_and_trailing_dots() {
        assert_eq!(name_slug(r#"a<b>c:d"e|f?g*h\i"#), "a-b-c-d-e-f-g-h-i");
        assert_eq!(name_slug("name..."), "name");
        assert_eq!(name_slug("  .lead"), "lead");
        assert_eq!(name_slug("tab\there\u{1}"), "tab-here");
        assert_eq!(name_slug("--x--"), "x");
    }

    #[test]
    fn name_slug_suffixes_reserved_names() {
        assert_eq!(name_slug("CON"), "con_");
        assert_eq!(name_slug("nul"), "nul_");
        assert_eq!(name_slug("Com1"), "com1_");
        assert_eq!(name_slug("lpt9"), "lpt9_");
        assert_eq!(name_slug("aux.txt"), "aux_.txt");
        assert_eq!(name_slug("console"), "console");
        assert_eq!(name_slug("com10"), "com10");
    }

    #[test]
    fn name_slug_empty_is_unnamed() {
        assert_eq!(name_slug(""), "unnamed");
        assert_eq!(name_slug("..."), "unnamed");
        assert_eq!(name_slug("???"), "unnamed");
    }

    #[test]
    fn single_repo_worktree_path_is_the_name_slot() {
        let root = PathBuf::from("wt-root");
        assert_eq!(
            single_worktree_path(&root, "feature/x", "My Repo"),
            root.join("wt.feature-x").join("my-repo")
        );
    }

    #[cfg(windows)]
    #[test]
    fn workspace_worktree_paths_single_member_windows() {
        let root = PathBuf::from(r"C:\wt");
        assert_eq!(
            single_worktree_path(&root, "main", "foo"),
            PathBuf::from(r"C:\wt\wt.main\foo")
        );
    }

    #[cfg(windows)]
    #[test]
    fn workspace_worktree_paths_one_member_workspace_windows() {
        let root = PathBuf::from(r"C:\wt");
        let members = paths(&[r"X:\dev\foo"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "main", "ws");
        assert_eq!(got, vec![PathBuf::from(r"C:\wt\wt.main\ws\foo")]);
    }

    #[cfg(windows)]
    #[test]
    fn workspace_worktree_paths_sibling_members_windows() {
        let root = PathBuf::from(r"C:\wt");
        let members = paths(&[r"X:\dev\repo1", r"X:\dev\repo2"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "feature/x", "ws");
        assert_eq!(
            got,
            vec![
                PathBuf::from(r"C:\wt\wt.feature-x\ws\repo1"),
                PathBuf::from(r"C:\wt\wt.feature-x\ws\repo2"),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn workspace_worktree_paths_nested_parents_windows() {
        let root = PathBuf::from(r"C:\wt");
        let members = paths(&[r"X:\dev\a\repo1", r"X:\dev\b\repo2"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "main", "ws");
        assert_eq!(
            got,
            vec![
                PathBuf::from(r"C:\wt\wt.main\ws\a\repo1"),
                PathBuf::from(r"C:\wt\wt.main\ws\b\repo2"),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn workspace_worktree_paths_ancestor_of_other_windows() {
        // Member-1 is an ancestor of member-2's parent. Anchor is the common
        // prefix of the *parents* (`X:\dev`), which keeps the group folder
        // from overlapping with `repo1` itself.
        let root = PathBuf::from(r"C:\wt");
        let members = paths(&[r"X:\dev\repo1", r"X:\dev\repo1\sub"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "main", "ws");
        assert_eq!(
            got,
            vec![
                PathBuf::from(r"C:\wt\wt.main\ws\repo1"),
                PathBuf::from(r"C:\wt\wt.main\ws\repo1\sub"),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn workspace_worktree_paths_cross_drive_fallback_windows() {
        let root = PathBuf::from(r"C:\wt");
        let members = paths(&[r"X:\foo", r"Y:\bar"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "main", "ws");
        assert_eq!(
            got,
            vec![
                PathBuf::from(r"C:\wt\wt.main\ws\foo"),
                PathBuf::from(r"C:\wt\wt.main\ws\Y\bar"),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn workspace_worktree_paths_cross_drive_collision_windows() {
        // Both members named `api`; the other drive's member sits under its
        // own anchor, so the leaves never meet.
        let root = PathBuf::from(r"C:\wt");
        let members = paths(&[r"X:\team-a\api", r"Y:\team-b\api"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "main", "ws");
        assert_eq!(
            got,
            vec![
                PathBuf::from(r"C:\wt\wt.main\ws\api"),
                PathBuf::from(r"C:\wt\wt.main\ws\Y\team-b\api"),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn workspace_worktree_paths_other_drive_never_meets_a_primary_offset() {
        // `Y:\b`'s anchor sanitizes to `Y`, which is also the first segment of
        // the primary drive's `X:\dev\Y\b` offset. The other drive's folder
        // takes the next free name instead of landing on the same path.
        let root = PathBuf::from(r"C:\wt");
        let members = paths(&[r"X:\dev\a", r"X:\dev\Y\b", r"Y:\b"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "main", "ws");
        assert_eq!(
            got,
            vec![
                PathBuf::from(r"C:\wt\wt.main\ws\a"),
                PathBuf::from(r"C:\wt\wt.main\ws\Y\b"),
                PathBuf::from(r"C:\wt\wt.main\ws\Y-2\b"),
            ]
        );
        for (i, a) in got.iter().enumerate() {
            for b in &got[i + 1..] {
                let ka = crate::paths::normalize_path_key(&a.to_string_lossy());
                let kb = crate::paths::normalize_path_key(&b.to_string_lossy());
                assert_ne!(ka, kb, "two members share {ka}");
                assert!(
                    !ka.starts_with(&format!("{kb}/")) && !kb.starts_with(&format!("{ka}/")),
                    "{ka} and {kb} nest"
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn borrowed_ideas_example_layout() {
        let root = PathBuf::from(r"C:\wt");
        let members = paths(&[r"D:\src\apps\web", r"D:\src\libs\core"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "feature/login", "shop");
        assert_eq!(
            got,
            vec![
                PathBuf::from(r"C:\wt\wt.feature-login\shop\apps\web"),
                PathBuf::from(r"C:\wt\wt.feature-login\shop\libs\core"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn borrowed_ideas_example_layout() {
        let root = PathBuf::from("/wt");
        let members = paths(&["/src/apps/web", "/src/libs/core"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "feature/login", "shop");
        assert_eq!(
            got,
            vec![
                PathBuf::from("/wt/wt.feature-login/shop/apps/web"),
                PathBuf::from("/wt/wt.feature-login/shop/libs/core"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn workspace_worktree_paths_unix_sibling_members() {
        let root = PathBuf::from("/wt");
        let members = paths(&["/home/u/r1", "/home/u/r2"]);
        let got = workspace_worktree_paths(&root, &refs(&members), "main", "ws");
        assert_eq!(
            got,
            vec![
                PathBuf::from("/wt/wt.main/ws/r1"),
                PathBuf::from("/wt/wt.main/ws/r2"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn workspace_worktree_paths_unix_single_member() {
        let root = PathBuf::from("/wt");
        assert_eq!(
            single_worktree_path(&root, "feature/x", "foo"),
            PathBuf::from("/wt/wt.feature-x/foo")
        );
    }

    // --- In-place checkout integration tests (shell real git) ---------------
    // The daemon shells `git` for everything, so these spin up a throwaway repo
    // and exercise the real preflight/checkout behavior rather than mocking.

    /// Create a throwaway git repo on `main` with a single committed file.
    async fn init_repo(tag: &str) -> PathBuf {
        // Under the temp root as the OS resolves it: git reports a worktree's
        // path canonicalised (`/tmp` is `/private/tmp` on macOS), and these
        // fixtures compare what git prints against the folder they made. Kept
        // as given on Windows, whose canonical form carries the verbatim
        // prefix `git` is never handed here.
        #[cfg(not(windows))]
        let temp =
            std::fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        #[cfg(windows)]
        let temp = std::env::temp_dir();
        let root = temp.join(format!("rt-git-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create repo dir");
        run_git(&root, &["init"]).await.expect("git init");
        run_git(&root, &["config", "user.email", "t@example.com"])
            .await
            .expect("config email");
        run_git(&root, &["config", "user.name", "Test"])
            .await
            .expect("config name");
        // A global commit.gpgsign=true without a usable key would block commits.
        run_git(&root, &["config", "commit.gpgsign", "false"])
            .await
            .expect("config gpgsign");
        std::fs::write(root.join("README.md"), "init\n").expect("seed file");
        run_git(&root, &["add", "."]).await.expect("git add");
        run_git(&root, &["commit", "-m", "init"])
            .await
            .expect("git commit");
        // Normalize the initial branch name regardless of git's default.
        run_git(&root, &["branch", "-M", "main"])
            .await
            .expect("rename to main");
        root
    }

    /// A path beside `repo` named after the repo's own leaf, so two test runs
    /// sharing the shared temp dir never collide on a fixed sibling name.
    fn sibling(repo: &Path, suffix: &str) -> PathBuf {
        repo.with_file_name(format!(
            "{}-{suffix}",
            repo.file_name()
                .expect("repo leaf")
                .to_string_lossy()
                .into_owned()
        ))
    }

    fn write_file(repo: &Path, name: &str, body: &str) {
        std::fs::write(repo.join(name), body).expect("write file");
    }

    /// A repo whose local `main` trails `origin/main` by `behind` commits —
    /// the exact shape of a repo driven entirely through worktrees, where
    /// every session forks off, works, and pushes, and nobody ever pulls the
    /// primary working tree. Returns the working repo; the bare origin lives
    /// alongside it and is removed with the same prefix.
    async fn init_stale_repo(tag: &str, behind: u32) -> PathBuf {
        let repo = init_repo(tag).await;
        let origin = repo.with_file_name(format!(
            "{}-origin",
            repo.file_name()
                .expect("repo leaf")
                .to_string_lossy()
                .into_owned()
        ));
        let _ = std::fs::remove_dir_all(&origin);
        std::fs::create_dir_all(&origin).expect("create origin dir");
        run_git(&origin, &["init", "--bare"])
            .await
            .expect("init bare origin");

        let origin_str = origin.to_string_lossy().into_owned();
        run_git(&repo, &["remote", "add", "origin", &origin_str])
            .await
            .expect("remote add");
        run_git(&repo, &["push", "-u", "origin", "main"])
            .await
            .expect("initial push");

        // Advance origin/main without moving local main: commit on a scratch
        // branch, push it onto main, then throw the scratch branch away.
        run_git(&repo, &["checkout", "-b", "scratch"])
            .await
            .expect("scratch branch");
        for i in 0..behind {
            write_file(&repo, &format!("upstream-{i}.txt"), "landed\n");
            run_git(&repo, &["add", "."]).await.expect("add");
            run_git(&repo, &["commit", "-m", &format!("upstream {i}")])
                .await
                .expect("commit");
        }
        run_git(&repo, &["push", "origin", "scratch:main"])
            .await
            .expect("push to main");
        run_git(&repo, &["checkout", "main"])
            .await
            .expect("back to main");
        run_git(&repo, &["branch", "-D", "scratch"])
            .await
            .expect("drop scratch");
        fetch(&repo).await.expect("fetch");
        repo
    }

    fn cleanup_stale_repo(repo: &Path) {
        let _ = std::fs::remove_dir_all(repo);
        let leaf = repo
            .file_name()
            .expect("repo leaf")
            .to_string_lossy()
            .into_owned();
        let _ = std::fs::remove_dir_all(repo.with_file_name(format!("{leaf}-origin")));
    }

    #[tokio::test]
    async fn resolve_base_ref_prefers_remote_tracking() {
        let repo = init_stale_repo("base-remote", 2).await;
        assert_eq!(
            remote_tracking_for(&repo, "main").await.as_deref(),
            Some("origin/main")
        );
        assert_eq!(resolve_base_ref(&repo, "main").await, "origin/main");
        cleanup_stale_repo(&repo);
    }

    #[tokio::test]
    async fn resolve_base_ref_leaves_a_remote_ref_alone() {
        let repo = init_stale_repo("base-already-remote", 1).await;
        // Must not compound into `origin/origin/main`.
        assert_eq!(resolve_base_ref(&repo, "origin/main").await, "origin/main");
        cleanup_stale_repo(&repo);
    }

    #[tokio::test]
    async fn resolve_base_ref_falls_back_without_a_remote() {
        let repo = init_repo("base-no-remote").await;
        assert_eq!(remote_tracking_for(&repo, "main").await, None);
        assert_eq!(resolve_base_ref(&repo, "main").await, "main");
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn fetch_without_a_remote_is_a_noop_success() {
        let repo = init_repo("fetch-no-remote").await;
        fetch(&repo).await.expect("fetch on remote-less repo is Ok");
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn ahead_behind_measures_local_main_against_origin() {
        let repo = init_stale_repo("stale-count", 3).await;
        assert_eq!(
            ahead_behind(&repo, "main", "origin/main").await,
            Some((0, 3)),
            "local main trails origin/main by the pushed commits"
        );
        cleanup_stale_repo(&repo);
    }

    /// The core of the fix: basing a worktree on the remote-tracking ref puts
    /// it on current work, while basing it on the stale local branch forks
    /// from wherever that branch was abandoned.
    #[tokio::test]
    async fn worktree_from_remote_ref_skips_the_stale_local_branch() {
        let repo = init_stale_repo("wt-remote-base", 4).await;
        let wt = sibling(&repo, "remote-base-tree");
        let _ = std::fs::remove_dir_all(&wt);

        worktree_add(&repo, &wt, "wt/fresh", Some("origin/main"))
            .await
            .expect("worktree from origin/main");
        assert_eq!(
            ahead_behind(&wt, "HEAD", "origin/main").await,
            Some((0, 0)),
            "worktree sits exactly on origin/main"
        );
        assert_eq!(
            ahead_behind(&wt, "HEAD", "main").await,
            Some((4, 0)),
            "and therefore ahead of the stale local main"
        );

        let _ = std::fs::remove_dir_all(&wt);
        cleanup_stale_repo(&repo);
    }

    /// Recreating an existing worktree must actually move its fork point.
    /// Mirrors the remove → delete-branch → re-add sequence the daemon runs
    /// for `WorktreeReusePolicy::RecreateFromBase`; without the branch delete
    /// the re-add fails on "branch already exists" and the stale worktree
    /// silently survives.
    #[tokio::test]
    async fn recreating_a_worktree_moves_it_off_the_stale_base() {
        let repo = init_stale_repo("wt-recreate", 5).await;
        let wt = sibling(&repo, "recreate-tree");
        let _ = std::fs::remove_dir_all(&wt);

        worktree_add(&repo, &wt, "wt/stale", Some("main"))
            .await
            .expect("worktree from stale local main");
        assert_eq!(
            ahead_behind(&wt, "HEAD", "origin/main").await,
            Some((0, 5)),
            "forked from the stale local main"
        );

        worktree_remove(&repo, &wt, WorktreeRemoveForce::Plain)
            .await
            .expect("remove worktree");
        delete_branch(&repo, "wt/stale")
            .await
            .expect("branch survives worktree removal and must be deleted");
        worktree_add(&repo, &wt, "wt/stale", Some("origin/main"))
            .await
            .expect("re-add from origin/main");
        assert_eq!(
            ahead_behind(&wt, "HEAD", "origin/main").await,
            Some((0, 0)),
            "recreated worktree is level with the remote"
        );

        let _ = std::fs::remove_dir_all(&wt);
        cleanup_stale_repo(&repo);
    }

    /// Commit `body` to `name` on the current branch and return its sha.
    async fn commit_file(repo: &Path, name: &str, body: &str) -> String {
        write_file(repo, name, body);
        run_git(repo, &["add", "."]).await.expect("add");
        run_git(repo, &["commit", "-m", name])
            .await
            .expect("commit");
        run_git(repo, &["rev-parse", "HEAD"])
            .await
            .expect("rev-parse")
            .trim()
            .to_string()
    }

    /// A branch that never moved off its base carries nothing unique, and
    /// ancestry is the cheapest way to say so.
    #[tokio::test]
    async fn branch_merge_status_reports_ancestry_for_an_untouched_branch() {
        let repo = init_repo("merge-ancestry").await;
        run_git(&repo, &["branch", "wt/fresh"])
            .await
            .expect("create branch");
        let status = branch_merge_status(&repo, "wt/fresh", &["main".to_string()])
            .await
            .expect("status");
        assert_eq!(
            status,
            BranchMergeStatus::Merged {
                into: "main".to_string(),
                via: protocol::MergeEvidence::Ancestry,
            }
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    /// The case the old `git branch -d` rule got wrong: the work landed on
    /// main under a different sha, so ancestry says no but the patch is
    /// already there.
    #[tokio::test]
    async fn branch_merge_status_sees_a_cherry_picked_land() {
        let repo = init_repo("merge-cherry").await;
        run_git(&repo, &["checkout", "-b", "wt/picked"])
            .await
            .expect("checkout branch");
        let sha = commit_file(&repo, "picked.txt", "landed elsewhere\n").await;
        run_git(&repo, &["checkout", "main"])
            .await
            .expect("back to main");
        // Move main off the fork point first: cherry-picking onto the exact
        // parent reproduces the original commit byte for byte, which would
        // fast-forward main and make this an ancestry case instead.
        commit_file(&repo, "main-only.txt", "diverged\n").await;
        run_git(&repo, &["cherry-pick", &sha])
            .await
            .expect("cherry-pick onto main");

        let status = branch_merge_status(&repo, "wt/picked", &["main".to_string()])
            .await
            .expect("status");
        assert_eq!(
            status,
            BranchMergeStatus::Merged {
                into: "main".to_string(),
                via: protocol::MergeEvidence::PatchEquivalent,
            }
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    /// Work pushed straight to the remote leaves the stale local `main`
    /// unaware of it; the remote-tracking target is the one that answers.
    #[tokio::test]
    async fn branch_merge_status_finds_a_remote_only_land() {
        let repo = init_stale_repo("merge-remote", 0).await;
        run_git(&repo, &["checkout", "-b", "wt/pushed"])
            .await
            .expect("checkout branch");
        commit_file(&repo, "pushed.txt", "on the remote\n").await;
        run_git(&repo, &["push", "origin", "wt/pushed:main"])
            .await
            .expect("push onto origin main");
        run_git(&repo, &["checkout", "main"])
            .await
            .expect("back to main");
        fetch(&repo).await.expect("fetch");

        let targets = vec!["main".to_string(), "origin/main".to_string()];
        let status = branch_merge_status(&repo, "wt/pushed", &targets)
            .await
            .expect("status");
        assert_eq!(
            status,
            BranchMergeStatus::Merged {
                into: "origin/main".to_string(),
                via: protocol::MergeEvidence::Ancestry,
            },
            "local main is stale; origin/main is the target that carries the work"
        );
        cleanup_stale_repo(&repo);
    }

    /// Nothing landed anywhere: the count is what the confirm dialog shows.
    #[tokio::test]
    async fn branch_merge_status_counts_unique_commits() {
        let repo = init_repo("merge-unique").await;
        run_git(&repo, &["checkout", "-b", "wt/unique"])
            .await
            .expect("checkout branch");
        commit_file(&repo, "one.txt", "first\n").await;
        commit_file(&repo, "two.txt", "second\n").await;
        run_git(&repo, &["checkout", "main"])
            .await
            .expect("back to main");

        let status = branch_merge_status(&repo, "wt/unique", &["main".to_string()])
            .await
            .expect("status");
        assert_eq!(status, BranchMergeStatus::Unmerged { unique_commits: 2 });
        let _ = std::fs::remove_dir_all(&repo);
    }

    /// A partially-landed branch still counts as unmerged, and the count
    /// excludes the commit that was picked across.
    #[tokio::test]
    async fn branch_merge_status_excludes_the_landed_half_from_the_count() {
        let repo = init_repo("merge-mixed").await;
        run_git(&repo, &["checkout", "-b", "wt/mixed"])
            .await
            .expect("checkout branch");
        let landed = commit_file(&repo, "landed.txt", "goes to main\n").await;
        commit_file(&repo, "stays.txt", "only here\n").await;
        run_git(&repo, &["checkout", "main"])
            .await
            .expect("back to main");
        run_git(&repo, &["cherry-pick", &landed])
            .await
            .expect("cherry-pick the first commit");

        let status = branch_merge_status(&repo, "wt/mixed", &["main".to_string()])
            .await
            .expect("status");
        assert_eq!(status, BranchMergeStatus::Unmerged { unique_commits: 1 });
        let _ = std::fs::remove_dir_all(&repo);
    }

    /// Both no-answer shapes are errors, never a silent "merged" that would
    /// license a delete.
    #[tokio::test]
    async fn branch_merge_status_errs_without_a_branch_or_a_target() {
        let repo = init_repo("merge-errors").await;
        assert!(
            branch_merge_status(&repo, "wt/ghost", &["main".to_string()])
                .await
                .is_err(),
            "a missing branch has no merge status"
        );
        run_git(&repo, &["branch", "wt/real"])
            .await
            .expect("create branch");
        assert!(
            branch_merge_status(&repo, "wt/real", &[]).await.is_err(),
            "nothing to measure against is an error, not a merge"
        );
        assert!(
            branch_merge_status(&repo, "wt/real", &["origin/nope".to_string()])
                .await
                .is_err(),
            "every target skipped is an error, not a merge"
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn a_z_list_keeps_a_newline_in_a_name_and_drops_prunable_entries() {
        let stdout = "worktree /repo/main\0HEAD 1\0branch refs/heads/main\0\0\
                      worktree /repo/a\nworktree /forged\0HEAD 2\0detached\0\0\
                      worktree /repo/gone\0HEAD 3\0prunable gitdir file points nowhere\0\0\
                      worktree /repo/locked\0HEAD 4\0locked why\nnot\0\0";
        assert_eq!(
            folders_in_z_list(stdout),
            [
                PathBuf::from("/repo/main"),
                PathBuf::from("/repo/a\nworktree /forged"),
                PathBuf::from("/repo/locked"),
            ]
        );
    }

    #[test]
    fn parse_worktree_list_keeps_prunable_and_locked_flags() {
        let stdout = "\
worktree /repo/main
HEAD 1111111111111111111111111111111111111111
branch refs/heads/main

worktree /repo/wt-prunable
HEAD 2222222222222222222222222222222222222222
branch refs/heads/wt/prunable
prunable gitdir file points to non-existent location

worktree /repo/wt-locked
HEAD 3333333333333333333333333333333333333333
branch refs/heads/wt/locked
locked

worktree /repo/wt-locked-with-reason
HEAD 4444444444444444444444444444444444444444
branch refs/heads/wt/locked-with-reason
locked reason text
";
        let entries = parse_worktree_list(stdout);

        assert_eq!(entries.len(), 4, "one entry per worktree block");
        assert_eq!(entries[0].branch, "main");
        assert_eq!(entries[0].path, PathBuf::from("/repo/main"));
        assert!(
            !entries[0].prunable && !entries[0].locked,
            "a plain entry carries neither flag"
        );

        assert_eq!(entries[1].branch, "wt/prunable");
        assert!(entries[1].prunable, "a prunable entry keeps its flag");
        assert!(!entries[1].locked);

        assert!(!entries[2].prunable);
        assert!(entries[2].locked, "a bare `locked` line is still a lock");

        assert!(!entries[3].prunable);
        assert!(
            entries[3].locked,
            "a reason after `locked ` does not hide the flag"
        );
    }

    #[tokio::test]
    async fn worktree_holding_branch_finds_the_checkout() {
        let repo = init_repo("holder").await;
        let wt = sibling(&repo, "wt");
        let _ = std::fs::remove_dir_all(&wt);
        worktree_add(&repo, &wt, "wt/held", Some("main"))
            .await
            .expect("worktree add");
        run_git(&repo, &["branch", "wt/loose"])
            .await
            .expect("create loose branch");

        let holder = worktree_holding_branch(&repo, "wt/held")
            .await
            .expect("held branch has a worktree");
        assert_eq!(
            crate::paths::normalize_path_key(&holder.to_string_lossy()),
            crate::paths::normalize_path_key(&wt.to_string_lossy())
        );
        assert!(
            worktree_holding_branch(&repo, "wt/loose").await.is_none(),
            "a branch with no worktree is held by nobody"
        );
        assert_eq!(
            worktree_holding_branch(&repo, "main")
                .await
                .map(|p| crate::paths::normalize_path_key(&p.to_string_lossy())),
            Some(crate::paths::normalize_path_key(&repo.to_string_lossy())),
            "the main worktree counts as a holder"
        );

        let _ = std::fs::remove_dir_all(&wt);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn a_hand_deleted_worktree_does_not_hold_its_branch() {
        let repo = init_repo("holder-hand-deleted").await;
        let wt = sibling(&repo, "wt-hand-deleted");
        let _ = std::fs::remove_dir_all(&wt);
        worktree_add(&repo, &wt, "wt/hand-deleted", Some("main"))
            .await
            .expect("worktree add");
        std::fs::remove_dir_all(&wt).expect("delete the worktree folder by hand");

        assert!(
            worktree_holding_branch(&repo, "wt/hand-deleted")
                .await
                .is_none(),
            "a worktree whose folder is gone must not hold its branch"
        );

        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn worktree_add_succeeds_after_its_branch_worktree_was_deleted_by_hand() {
        let repo = init_repo("add-after-hand-delete").await;
        let old = sibling(&repo, "wt-old");
        let new = sibling(&repo, "wt-new");
        let _ = std::fs::remove_dir_all(&old);
        let _ = std::fs::remove_dir_all(&new);
        worktree_add(&repo, &old, "wt/readd", Some("main"))
            .await
            .expect("first worktree add");
        std::fs::remove_dir_all(&old).expect("delete the worktree folder by hand");

        worktree_add(&repo, &new, "wt/readd", None)
            .await
            .expect("re-adding the branch after its worktree folder was deleted");

        let listing = run_git(&repo, &["worktree", "list", "--porcelain"])
            .await
            .expect("list worktrees");
        let want = crate::paths::normalize_path_key(&new.to_string_lossy());
        assert!(
            listing
                .lines()
                .filter_map(|line| line.strip_prefix("worktree "))
                .any(|named| crate::paths::normalize_path_key(named) == want),
            "git must name the new path {new:?} for wt/readd: {listing}"
        );

        let _ = std::fs::remove_dir_all(&new);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn worktree_add_does_not_unregister_another_unreachable_worktree() {
        let repo = init_repo("add-keeps-other").await;
        let a = sibling(&repo, "wt-a");
        let b = sibling(&repo, "wt-b");
        let new_a = sibling(&repo, "wt-a-new");
        for leftover in [&a, &b, &new_a] {
            let _ = std::fs::remove_dir_all(leftover);
        }
        worktree_add(&repo, &a, "wt/a", Some("main"))
            .await
            .expect("worktree add for a");
        worktree_add(&repo, &b, "wt/b", Some("main"))
            .await
            .expect("worktree add for b");
        // Both folders gone by hand: b's stands in for a worktree on a drive
        // that is unmounted right now, which a bare prune would drop as well.
        std::fs::remove_dir_all(&a).expect("delete a's folder by hand");
        std::fs::remove_dir_all(&b).expect("delete b's folder by hand");

        worktree_add(&repo, &new_a, "wt/a", None)
            .await
            .expect("re-adding a after its folder was deleted");

        let listing = run_git(&repo, &["worktree", "list", "--porcelain"])
            .await
            .expect("list worktrees");
        let b_key = crate::paths::normalize_path_key(&b.to_string_lossy());
        assert!(
            listing
                .lines()
                .filter_map(|line| line.strip_prefix("worktree "))
                .any(|named| crate::paths::normalize_path_key(named) == b_key),
            "adding a must not unregister the unrelated unreachable worktree b: {listing}"
        );

        let _ = std::fs::remove_dir_all(&new_a);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn list_remote_branches_reports_tracking_refs_without_head() {
        let repo = init_stale_repo("remote-list", 1).await;
        let remote = list_remote_branches(&repo).await.expect("list remotes");
        assert!(
            remote.contains(&"origin/main".to_string()),
            "expected origin/main in {remote:?}"
        );
        assert!(
            !remote.iter().any(|r| r.ends_with("/HEAD")),
            "symbolic HEAD alias must be filtered out of {remote:?}"
        );
        // The local list must stay local-only so `branch_exists` checks keep
        // their exact meaning.
        let local = list_branches(&repo).await.expect("list branches");
        assert_eq!(local, vec!["main".to_string()]);
        cleanup_stale_repo(&repo);
    }

    #[tokio::test]
    async fn preflight_same_branch_is_noop() {
        let repo = init_repo("preflight-same").await;
        let got = in_place_checkout_preflight(&repo, "main")
            .await
            .expect("preflight");
        assert_eq!(got, InPlaceCheckout::SameBranch);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn preflight_clean_other_branch_is_clean() {
        let repo = init_repo("preflight-clean").await;
        let got = in_place_checkout_preflight(&repo, "feature")
            .await
            .expect("preflight");
        assert_eq!(got, InPlaceCheckout::Clean);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn preflight_dirty_counts_changes() {
        let repo = init_repo("preflight-dirty").await;
        write_file(&repo, "scratch.txt", "uncommitted\n");
        let got = in_place_checkout_preflight(&repo, "feature")
            .await
            .expect("preflight");
        assert_eq!(got, InPlaceCheckout::Dirty { count: 1 });
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn checkout_same_branch_never_touches_dirty_tree() {
        let repo = init_repo("co-same").await;
        write_file(&repo, "scratch.txt", "uncommitted\n");
        // Spawning against the branch you're already on is a no-op even when
        // the tree is dirty, and needs no strategy.
        checkout_in_place(&repo, "main", Some("main"), None)
            .await
            .expect("same-branch checkout is a no-op");
        assert!(repo.join("scratch.txt").exists(), "dirty file untouched");
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn checkout_clean_creates_and_switches_branch() {
        let repo = init_repo("co-clean").await;
        checkout_in_place(&repo, "feature", Some("main"), None)
            .await
            .expect("clean switch");
        assert_eq!(
            current_branch(&repo).await.expect("branch").as_deref(),
            Some("feature")
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn checkout_dirty_without_strategy_errors() {
        let repo = init_repo("co-dirty-none").await;
        write_file(&repo, "scratch.txt", "uncommitted\n");
        let result = checkout_in_place(&repo, "feature", Some("main"), None).await;
        assert!(result.is_err(), "dirty in-place switch must refuse");
        assert_eq!(
            current_branch(&repo).await.expect("branch").as_deref(),
            Some("main"),
            "stays on the original branch after refusing"
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn checkout_carry_keeps_changes_on_new_branch() {
        let repo = init_repo("co-carry").await;
        // Modify a tracked file; carrying applies cleanly onto a branch forked
        // from the same commit.
        write_file(&repo, "README.md", "carried edit\n");
        checkout_in_place(
            &repo,
            "feature",
            Some("main"),
            Some(protocol::CheckoutStrategy::Carry),
        )
        .await
        .expect("carry switch");
        assert_eq!(
            current_branch(&repo).await.expect("branch").as_deref(),
            Some("feature")
        );
        let body = std::fs::read_to_string(repo.join("README.md")).expect("read README");
        assert_eq!(body, "carried edit\n", "edit carried across the switch");
        assert!(
            !is_clean(&repo).await.expect("clean check"),
            "carried change is still uncommitted on the new branch"
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test]
    async fn checkout_stash_cleans_tree_and_leaves_stash() {
        let repo = init_repo("co-stash").await;
        write_file(&repo, "README.md", "stashed edit\n");
        write_file(&repo, "scratch.txt", "untracked too\n");
        checkout_in_place(
            &repo,
            "feature",
            Some("main"),
            Some(protocol::CheckoutStrategy::Stash),
        )
        .await
        .expect("stash switch");
        assert_eq!(
            current_branch(&repo).await.expect("branch").as_deref(),
            Some("feature")
        );
        assert!(
            is_clean(&repo).await.expect("clean check"),
            "tree is clean after stashing"
        );
        let stashes = run_git(&repo, &["stash", "list"])
            .await
            .expect("stash list");
        assert!(
            stashes.contains("switching to feature"),
            "stash left for the user to pop: {stashes:?}"
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    /// Creating a worktree branch named after a remote-tracking ref would
    /// materialize `refs/heads/origin/main`, making every later `origin/main`
    /// reference ambiguous. The add must refuse instead.
    #[tokio::test]
    async fn worktree_add_rejects_remote_tracking_branch_name() {
        let repo = init_stale_repo("wt-remote-name", 1).await;
        let wt = sibling(&repo, "remote-name-tree");
        let _ = std::fs::remove_dir_all(&wt);

        let result = worktree_add(&repo, &wt, "origin/main", Some("origin/main")).await;
        assert!(
            result.is_err(),
            "branch name shadowing a remote-tracking ref must refuse"
        );
        let message = format!("{:#}", result.expect_err("checked above"));
        assert!(
            message.contains("remote-tracking"),
            "error names the cause: {message}"
        );
        assert!(
            !full_ref_exists(&repo, "refs/heads/origin/main").await,
            "no shadowing local branch was created"
        );

        let _ = std::fs::remove_dir_all(&wt);
        cleanup_stale_repo(&repo);
    }

    #[tokio::test]
    async fn checkout_in_place_rejects_remote_tracking_branch_name() {
        let repo = init_stale_repo("co-remote-name", 1).await;
        let result = checkout_in_place(&repo, "origin/main", Some("main"), None).await;
        assert!(
            result.is_err(),
            "in-place checkout of a remote-tracking name must refuse"
        );
        assert_eq!(
            current_branch(&repo).await.expect("branch").as_deref(),
            Some("main"),
            "stays attached to the original branch"
        );
        assert!(
            !full_ref_exists(&repo, "refs/heads/origin/main").await,
            "no shadowing local branch was created"
        );
        cleanup_stale_repo(&repo);
    }

    /// The existence probe must mean "local branch exists", not "the name
    /// resolves to something". A tag sharing the name used to win the probe,
    /// so the checkout landed on the tag as a detached HEAD instead of
    /// creating the requested branch.
    #[tokio::test]
    async fn checkout_creates_branch_even_when_a_tag_shadows_the_name() {
        let repo = init_repo("co-tag-shadow").await;
        run_git(&repo, &["tag", "v-shadow"]).await.expect("tag");
        checkout_in_place(&repo, "v-shadow", Some("main"), None)
            .await
            .expect("checkout creates the branch");
        // `--abbrev-ref` would print `heads/v-shadow` here (the tag makes the
        // bare name ambiguous), so assert on the full symbolic ref instead.
        let head = run_git(&repo, &["symbolic-ref", "HEAD"])
            .await
            .expect("HEAD is attached to a branch, not detached on the tag");
        assert_eq!(head.trim(), "refs/heads/v-shadow");
        let _ = std::fs::remove_dir_all(&repo);
    }
}
