//! Opening what a terminal link points at: a URL in the browser, a path with a
//! `:line` in VS Code at that line, and a plain path in the app the OS has
//! registered for it.
//!
//! A path resolves against the session's folders and the first reading of the
//! link that exists on disk wins, so a path stitched over-eagerly across a
//! row break degrades to the fragment that was on screen. A network path is
//! only looked at on a host behind a mapped drive or one the user listed, and
//! a file whose default action runs code is only opened once the user says so.
//! Everything here that touches the system runs off the UI thread.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use protocol::{RepoEntry, SessionSnapshot, WorkspaceEntry};

use crate::links::{TerminalLinkCandidate, fragment_position};
use crate::sidebar::load_unc_hosts;
use crate::viewer_tab;

#[cfg(any(unix, test))]
mod page_unix;
mod tracked;

/// The extensions whose default action runs code, besides the types Windows
/// itself counts a risk: a link to one asks before it opens.
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe",
    "bat",
    "cmd",
    "com",
    "ps1",
    "psm1",
    "psc1",
    "vbs",
    "vbe",
    "vb",
    "js",
    "jse",
    "ws",
    "wsf",
    "wsh",
    "hta",
    "msi",
    "msp",
    "msc",
    "lnk",
    "url",
    "scr",
    "scf",
    "pif",
    "cpl",
    "reg",
    "inf",
    "jar",
    "py",
    "pyw",
    "sh",
    "bash",
    "chm",
    "xll",
    "gadget",
    "cmdline",
    "appref-ms",
    "application",
    "appx",
    "appxbundle",
    "msix",
    "msixbundle",
    "appinstaller",
    "settingcontent-ms",
    "library-ms",
    "search-ms",
];

/// Where a terminal link is opened. The client passes [`SystemOpener`], or
/// [`LoggingOpener`] around it when its window is cloaked; a spec passes a
/// recorder, since the test platform cannot open anything. Every method may
/// block, so each runs on a background thread.
pub trait Opener: Send + Sync {
    /// Opens `url`: an `http` or `https` URL [`validate_http_url`] passed,
    /// or the `ms-settings:` URI of Windows' notification settings.
    ///
    /// # Errors
    /// When the URL could not be handed to the browser.
    fn url(&self, url: &str) -> Result<(), String>;

    /// Whether the OS has the URL scheme `scheme`, given without its `://`,
    /// registered to open an app. Windows asks the per-user class
    /// `HKCU\Software\Classes\<scheme>` and then the merged `HKCR\<scheme>`,
    /// either key being enough; macOS asks `NSWorkspace` for the app that
    /// opens a `<scheme>:` URL; every other OS answers `false`. Reads only.
    fn scheme_registered(&self, scheme: &str) -> bool;

    /// Opens `url` in the Linear desktop app: a `linear://` address on
    /// `linear.app` that [`validate_linear_url`] passed.
    ///
    /// # Errors
    /// When the address is not one [`validate_linear_url`] accepts, or the
    /// app would not start.
    fn linear_app(&self, url: &str) -> Result<(), String>;

    /// Opens `path` in VS Code at `line` and `column`, both 1-based.
    ///
    /// # Errors
    /// [`OpenFailure::VsCodeNotFound`] when no VS Code is installed where it
    /// is looked for, else why it would not start.
    fn vscode(&self, path: &Path, line: u32, column: u32) -> Result<(), OpenFailure>;

    /// Opens `paths` in VS Code as one multi-root workspace: the first as the
    /// window's folder and every other added to it.
    ///
    /// # Errors
    /// [`OpenFailure::VsCodeNotFound`] when no VS Code is installed where it
    /// is looked for, else why it would not start; an empty list is a
    /// [`OpenFailure::Failed`].
    fn vscode_folder(&self, paths: &[PathBuf]) -> Result<(), OpenFailure>;

    /// Opens the `.code-workspace` file `path` in VS Code.
    ///
    /// # Errors
    /// [`OpenFailure::VsCodeNotFound`] when no VS Code is installed where it
    /// is looked for, else why it would not start.
    fn vscode_workspace(&self, path: &Path) -> Result<(), OpenFailure>;

    /// Opens `path` with the app the OS has registered for it, which asks
    /// the user to pick one for a type it has none for; a folder opens in
    /// the file manager.
    ///
    /// # Errors
    /// When the OS refused to open it.
    fn default_app(&self, path: &Path) -> Result<(), String>;

    /// Opens the web page `path` in the browser with `suffix`, its `?query`
    /// and/or `#fragment` as the link wrote it, after it; where that cannot
    /// be done, the page opens at its top.
    ///
    /// # Errors
    /// When the OS refused to open it.
    fn page(&self, path: &Path, suffix: &str) -> Result<(), String>;

    /// Shows `path` selected in its folder in the file manager.
    ///
    /// # Errors
    /// When the file manager would not start.
    fn reveal(&self, path: &Path) -> Result<(), String>;

    /// The hosts behind the network drives mapped right now.
    fn mapped_unc_hosts(&self) -> Vec<String>;

    /// Whether Windows counts files of type `extension`, given with its
    /// leading dot (`.exe`), a risk to open.
    fn is_dangerous_type(&self, extension: &str) -> bool;

    /// `reading` canonicalized when it exists, else `None`; the error says
    /// why an existing reading could not be canonicalized. Only asked about
    /// a reading on a network host once that host passed the allowlist.
    fn existing(&self, reading: &Path) -> Option<Result<PathBuf, String>>;

    /// Whether `path` exists right now. A container menu asks it of the
    /// folders and workspace file its open rows target, and every folder or
    /// workspace job asks it before it opens one.
    fn path_exists(&self, path: &Path) -> bool;

    /// Whether `path` is a file right now, not a folder: a link opens as a
    /// page only when it is.
    fn is_file(&self, path: &Path) -> bool;

    /// The top folder of the git repo `dir` sits in and that repo's files,
    /// tracked and untracked but not ignored, each relative to the top with
    /// `/` between its parts; `None` when `dir` is in no repo or git could
    /// not be run.
    fn repo_files(&self, dir: &Path) -> Option<(PathBuf, Vec<String>)>;
}

/// Why an open did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenFailure {
    /// No VS Code command was found to start.
    VsCodeNotFound,
    /// What went wrong, for the user.
    Failed(String),
}

/// The opener the client runs with: the browser, VS Code and the shell.
pub struct SystemOpener;

impl Opener for SystemOpener {
    fn url(&self, url: &str) -> Result<(), String> {
        shell_open(OsStr::new(url)).map_err(|err| format!("open {url}: {err}"))
    }

    fn scheme_registered(&self, scheme: &str) -> bool {
        scheme_registered(scheme)
    }

    fn linear_app(&self, url: &str) -> Result<(), String> {
        let url = validate_linear_url(url)?;
        shell_open(OsStr::new(url)).map_err(|err| format!("open {url}: {err}"))
    }

    fn vscode(&self, path: &Path, line: u32, column: u32) -> Result<(), OpenFailure> {
        spawn_vscode(path, line, column)
    }

    fn vscode_folder(&self, paths: &[PathBuf]) -> Result<(), OpenFailure> {
        spawn_vscode_paths(paths)
    }

    fn vscode_workspace(&self, path: &Path) -> Result<(), OpenFailure> {
        spawn_vscode_paths(&[path.to_path_buf()])
    }

    fn default_app(&self, path: &Path) -> Result<(), String> {
        if path.is_dir() {
            open_folder(path)
        } else {
            shell_open(path.as_os_str()).map_err(|err| format!("open {}: {err}", path.display()))
        }
    }

    fn page(&self, path: &Path, suffix: &str) -> Result<(), String> {
        open_page(path, suffix)
    }

    fn reveal(&self, path: &Path) -> Result<(), String> {
        reveal_in_folder(path)
    }

    fn mapped_unc_hosts(&self) -> Vec<String> {
        mapped_unc_hosts()
    }

    fn is_dangerous_type(&self, extension: &str) -> bool {
        dangerous_file_type(extension)
    }

    fn existing(&self, reading: &Path) -> Option<Result<PathBuf, String>> {
        existing_on_disk(reading)
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn repo_files(&self, dir: &Path) -> Option<(PathBuf, Vec<String>)> {
        tracked::repo_files(dir)
    }
}

/// The opener of a cloaked window, which must never put anything on the
/// desktop it runs on: each open only says what it would have done. What
/// a link resolves to still reads the real file system.
pub struct LoggingOpener(SystemOpener);

impl Opener for LoggingOpener {
    fn url(&self, url: &str) -> Result<(), String> {
        tracing::info!("a cloaked window would open url: {url}");
        Ok(())
    }

    fn scheme_registered(&self, scheme: &str) -> bool {
        self.0.scheme_registered(scheme)
    }

    fn linear_app(&self, url: &str) -> Result<(), String> {
        tracing::info!("a cloaked window would open the Linear app: {url}");
        Ok(())
    }

    fn vscode(&self, path: &Path, line: u32, column: u32) -> Result<(), OpenFailure> {
        tracing::info!(
            "a cloaked window would open vscode: {}:{line}:{column}",
            path.display()
        );
        Ok(())
    }

    fn vscode_folder(&self, paths: &[PathBuf]) -> Result<(), OpenFailure> {
        let folders: Vec<String> = paths
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        tracing::info!(
            "a cloaked window would open vscode_folder: {}",
            folders.join(", ")
        );
        Ok(())
    }

    fn vscode_workspace(&self, path: &Path) -> Result<(), OpenFailure> {
        tracing::info!(
            "a cloaked window would open vscode_workspace: {}",
            path.display()
        );
        Ok(())
    }

    fn default_app(&self, path: &Path) -> Result<(), String> {
        tracing::info!(
            "a cloaked window would open default_app: {}",
            path.display()
        );
        Ok(())
    }

    fn page(&self, path: &Path, suffix: &str) -> Result<(), String> {
        tracing::info!(
            "a cloaked window would open page: {}{suffix}",
            path.display()
        );
        Ok(())
    }

    fn reveal(&self, path: &Path) -> Result<(), String> {
        tracing::info!("a cloaked window would open reveal: {}", path.display());
        Ok(())
    }

    fn mapped_unc_hosts(&self) -> Vec<String> {
        self.0.mapped_unc_hosts()
    }

    fn is_dangerous_type(&self, extension: &str) -> bool {
        self.0.is_dangerous_type(extension)
    }

    fn existing(&self, reading: &Path) -> Option<Result<PathBuf, String>> {
        self.0.existing(reading)
    }

    fn path_exists(&self, path: &Path) -> bool {
        self.0.path_exists(path)
    }

    fn is_file(&self, path: &Path) -> bool {
        self.0.is_file(path)
    }

    fn repo_files(&self, dir: &Path) -> Option<(PathBuf, Vec<String>)> {
        self.0.repo_files(dir)
    }
}

/// The opener a window runs with: [`SystemOpener`] as usual, or
/// [`LoggingOpener`] around it for a window that is never shown.
#[must_use]
pub fn opener_for(offscreen: bool) -> Arc<dyn Opener> {
    if offscreen {
        Arc::new(LoggingOpener(SystemOpener))
    } else {
        Arc::new(SystemOpener)
    }
}

/// How a resolved link path is opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenAction {
    /// The link carried a `:line[:col]`, which only an editor can honour.
    VsCode {
        path: PathBuf,
        line: u32,
        column: Option<u32>,
    },
    /// A plain path, for the app the OS picks.
    DefaultApp(PathBuf),
    /// A web page whose link carried a `?query` and/or `#fragment`, which
    /// only the browser can honour.
    Page { path: PathBuf, suffix: String },
    /// A Markdown file whose link carried a `#fragment` that names no line:
    /// the slug of the heading the viewer opens it at. Anything else opens
    /// it as [`OpenAction::DefaultApp`] does.
    Heading { path: PathBuf, anchor: String },
}

/// What a path link's click asked for: the default app (VS Code at a line),
/// the viewer, the file's folder, or the file opened from its synced folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkAction {
    DefaultApp,
    Viewer,
    Folder,
    /// A remote file's whole folder fetched first, then the file opened from
    /// it as [`Self::DefaultApp`] opens it.
    SyncFolderAndOpen,
}

impl LinkAction {
    /// Whether a remote file's fetch for this action goes on to fetch the
    /// file's whole folder.
    pub(crate) fn brings_folder(self) -> bool {
        match self {
            Self::Folder | Self::SyncFolderAndOpen => true,
            Self::DefaultApp | Self::Viewer => false,
        }
    }
}

/// Where a workspace row's "Open in VS Code" points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VsCodeTarget {
    /// A linked `.code-workspace` file.
    WorkspaceFile(PathBuf),
    /// The members' folders, opened as a multi-root workspace.
    Folders(Vec<PathBuf>),
}

/// The folder the registered repo `repo_id` lives in; a blank path names
/// none.
#[must_use]
pub fn repo_folder(repos: &[RepoEntry], repo_id: &str) -> Option<PathBuf> {
    repos
        .iter()
        .find(|repo| repo.id == repo_id)
        .map(|repo| repo.path.trim())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

/// Where the workspace `workspace_id` opens in VS Code: its linked
/// `.code-workspace` file when it has one, else its members' folders in
/// member order, missing or blank ones skipped. `None` when neither yields
/// a path.
#[must_use]
pub fn workspace_vscode_target(
    workspaces: &[WorkspaceEntry],
    repos: &[RepoEntry],
    workspace_id: &str,
) -> Option<VsCodeTarget> {
    let workspace = workspaces
        .iter()
        .find(|workspace| workspace.id == workspace_id)?;
    if let Some(linked) = workspace
        .linked_vscode_workspace
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        return Some(VsCodeTarget::WorkspaceFile(PathBuf::from(linked)));
    }
    let folders: Vec<PathBuf> = workspace
        .member_repo_ids
        .iter()
        .filter_map(|id| repo_folder(repos, id))
        .collect();
    (!folders.is_empty()).then_some(VsCodeTarget::Folders(folders))
}

/// The repo `repo_id`'s folder as the path Copy path puts on the clipboard.
#[must_use]
pub fn copy_path(repos: &[RepoEntry], repo_id: &str) -> Option<String> {
    repo_folder(repos, repo_id).map(|path| path.to_string_lossy().into_owned())
}

/// One thing handed to the [`Opener`] on a background thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenJob {
    Url(String),
    VsCode {
        path: PathBuf,
        line: u32,
        column: u32,
    },
    /// A folder in the OS file manager.
    Folder(PathBuf),
    /// Folders opened in VS Code as one multi-root workspace.
    VsCodeFolder(Vec<PathBuf>),
    /// A `.code-workspace` file opened in VS Code.
    VsCodeWorkspace(PathBuf),
    /// A file for its default app. Unless the user `confirmed` it, a file
    /// that runs code comes back as [`JobOutcome::AskFirst`] unopened.
    DefaultApp {
        path: PathBuf,
        confirmed: bool,
    },
    /// A web page in the browser, at its `?query` and/or `#fragment`.
    Page {
        path: PathBuf,
        suffix: String,
    },
    Reveal(PathBuf),
    /// A Linear issue: in the Linear desktop app at `app_url` when its URL
    /// scheme is registered, else in the browser at `web_url`; an app open
    /// that fails opens `web_url` too.
    LinearIssue {
        app_url: String,
        web_url: String,
    },
}

/// How a job that did not fail ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    Opened,
    /// The file runs code and nobody said to run it yet: ask first.
    AskFirst(PathBuf),
}

impl OpenJob {
    /// The folders and workspace file the job opens, which must still exist
    /// for it to open them; empty for any other job.
    #[must_use]
    pub fn target_paths(&self) -> &[PathBuf] {
        match self {
            Self::Folder(path) | Self::VsCodeWorkspace(path) => std::slice::from_ref(path),
            Self::VsCodeFolder(paths) => paths,
            Self::Url(_)
            | Self::VsCode { .. }
            | Self::DefaultApp { .. }
            | Self::Page { .. }
            | Self::Reveal(_)
            | Self::LinearIssue { .. } => &[],
        }
    }

    /// Hands the job to `opener`. Blocks, so it runs off the UI thread. A
    /// folder or workspace file that no longer exists fails the job before
    /// the opener sees it; a multi-root job drops its missing folders and
    /// fails only when none is left.
    ///
    /// # Errors
    /// Why the opener did not open it.
    pub fn run(&self, opener: &dyn Opener) -> Result<JobOutcome, OpenFailure> {
        let gone =
            |path: &Path| OpenFailure::Failed(format!("{} no longer exists", path.display()));
        match self {
            Self::Url(url) => opener.url(url).map_err(OpenFailure::Failed),
            Self::VsCode { path, line, column } => opener.vscode(path, *line, *column),
            Self::VsCodeFolder(paths) => {
                let present: Vec<PathBuf> = paths
                    .iter()
                    .filter(|path| opener.path_exists(path))
                    .cloned()
                    .collect();
                match paths.first() {
                    Some(first) if present.is_empty() => Err(gone(first)),
                    _ => opener.vscode_folder(&present),
                }
            }
            Self::VsCodeWorkspace(path) | Self::Folder(path) if !opener.path_exists(path) => {
                Err(gone(path))
            }
            Self::VsCodeWorkspace(path) => opener.vscode_workspace(path),
            Self::DefaultApp {
                path,
                confirmed: false,
            } if runs_code(path, opener) => return Ok(JobOutcome::AskFirst(path.clone())),
            Self::Folder(path) | Self::DefaultApp { path, .. } => {
                opener.default_app(path).map_err(OpenFailure::Failed)
            }
            Self::Page { path, suffix } => opener.page(path, suffix).map_err(OpenFailure::Failed),
            Self::Reveal(path) => opener.reveal(path).map_err(OpenFailure::Failed),
            Self::LinearIssue { app_url, web_url } => {
                open_linear_issue(opener, app_url, web_url).map_err(OpenFailure::Failed)
            }
        }
        .map(|()| JobOutcome::Opened)
    }
}

/// Opens the Linear issue at `app_url` in the Linear app when `opener` has
/// the app's scheme registered, else at its web address `web_url`; an app
/// open that fails falls back to the web address too, since the shell can
/// find a registered scheme whose app is gone.
fn open_linear_issue(opener: &dyn Opener, app_url: &str, web_url: &str) -> Result<(), String> {
    if opener.scheme_registered(LINEAR_SCHEME) {
        match opener.linear_app(app_url) {
            Ok(()) => return Ok(()),
            Err(err) => tracing::warn!(
                "could not open {app_url} in the Linear app, so the issue opens on the web: {err}"
            ),
        }
    }
    opener.url(web_url)
}

/// What a path link came to once its readings were checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// A reading exists; this is how to open it.
    Open(OpenAction),
    /// Several readings exist: the same path, found in more than one of the
    /// session's folders, and not in its current one. One action per file,
    /// in folder order, for the click to pick among.
    Several(Vec<OpenAction>),
    /// No reading exists, for the reason given.
    NotFound(String),
    /// The link names a network host that is neither mapped nor listed, so
    /// nothing was looked up.
    Refused { host: String },
}

/// The folders a session's relative link paths resolve against: its current
/// folder, then its members' worktrees, then its own worktrees, blanks left
/// out and each folder once, in that order.
#[must_use]
pub fn base_dirs(session: &SessionSnapshot) -> Vec<String> {
    let all = session
        .current_cwd
        .iter()
        .chain(session.members.iter().map(|member| &member.worktree_path))
        .chain(session.worktree_paths.iter());
    let mut dirs: Vec<String> = Vec::new();
    for dir in all {
        if !dir.is_empty() && !dirs.contains(dir) {
            dirs.push(dir.clone());
        }
    }
    dirs
}

/// Accepts only `http://` and `https://` URLs with no whitespace or control
/// characters in them.
///
/// # Errors
/// Names what is wrong with `url`.
pub fn validate_http_url(url: &str) -> Result<&str, String> {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains whitespace or control characters".to_owned());
    }
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err("only http:// and https:// URLs can be opened".to_owned());
    }
    Ok(url)
}

/// The URL scheme the Linear desktop app registers for its issue links.
pub const LINEAR_SCHEME: &str = "linear";

/// Accepts only `linear://` addresses on `linear.app` with no whitespace or
/// control characters in them: the form the Linear desktop app opens.
///
/// # Errors
/// Names what is wrong with `url`.
pub fn validate_linear_url(url: &str) -> Result<&str, String> {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains whitespace or control characters".to_owned());
    }
    if !url.to_ascii_lowercase().starts_with("linear://linear.app/") {
        return Err(
            "only linear:// addresses on linear.app can be opened in the Linear app".to_owned(),
        );
    }
    Ok(url)
}

/// The Linear app's address for the issue at web address `web_url`: its
/// `http` or `https` scheme swapped for `linear://`, the workspace, the
/// identifier, the slug and the `?query` and `#fragment` kept as written.
/// `None` when `web_url` is no address on `linear.app`, or the app address
/// built from it is not one [`validate_linear_url`] accepts.
#[must_use]
pub fn linear_app_url(web_url: &str) -> Option<String> {
    let lower = web_url.to_ascii_lowercase();
    let scheme_len = ["https://", "http://"]
        .into_iter()
        .find_map(|scheme| lower.strip_prefix(scheme).map(|_| scheme.len()))?;
    if !lower
        .get(scheme_len..)
        .is_some_and(|rest| rest.starts_with("linear.app/"))
    {
        return None;
    }
    let app = format!("linear://{}", web_url.get(scheme_len..)?);
    validate_linear_url(&app).ok().map(str::to_owned)
}

/// Whether `path`'s default action runs code: its extension is in
/// [`EXECUTABLE_EXTENSIONS`], or `opener` says Windows counts its type a risk.
#[must_use]
pub fn runs_code(path: &Path, opener: &dyn Opener) -> bool {
    let Some(ext) = path.extension().and_then(OsStr::to_str) else {
        return false;
    };
    EXECUTABLE_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(ext))
        || opener.is_dangerous_type(&format!(".{ext}"))
}

/// The host of a `\\host\…` or `//host/…` path.
#[must_use]
pub fn unc_host(path: &str) -> Option<&str> {
    let mut chars = path.chars();
    let separator = |c: Option<char>| matches!(c, Some('\\' | '/'));
    if !separator(chars.next()) || !separator(chars.next()) {
        return None;
    }
    let host = chars.as_str().split(['\\', '/']).next().unwrap_or_default();
    (!host.is_empty()).then_some(host)
}

/// Checks a path link's readings and picks how to open the first that
/// exists under `base_dirs`. A reading on a network host that is neither
/// listed under `unc_hosts` in the layout file in `ui_dir`, read afresh here,
/// nor behind a drive `opener` reports mapped refuses the link before any
/// reading is looked up. Touches the file system and the network, so it runs
/// off the UI thread.
#[must_use]
pub fn resolve_link(
    candidates: &[TerminalLinkCandidate],
    base_dirs: &[String],
    ui_dir: Option<&Path>,
    opener: &dyn Opener,
) -> Resolution {
    let resolution = resolve_with(
        candidates,
        base_dirs,
        || ui_dir.map_or_default(load_unc_hosts),
        || opener.mapped_unc_hosts(),
        |reading| opener.existing(reading),
    );
    page_only_for_a_file(resolution, |path| opener.is_file(path))
}

/// [`resolve_link`], but a path the session's current folder does not hold
/// and two or more of the session's other folders do resolves to
/// [`Resolution::Several`], one action per file, for the click to pick
/// among instead of opening the first. A network host that is neither
/// listed under `unc_hosts` in the layout file in `ui_dir`, read afresh
/// here, nor behind a drive `opener` reports refuses the link before any
/// reading is looked up. Touches the file system and the network, so it
/// runs off the UI thread.
#[must_use]
pub fn resolve_link_choices(
    candidates: &[TerminalLinkCandidate],
    base_dirs: &[String],
    ui_dir: Option<&Path>,
    opener: &dyn Opener,
) -> Resolution {
    let resolution = resolve_choices_with(
        candidates,
        base_dirs,
        || ui_dir.map_or_default(load_unc_hosts),
        || opener.mapped_unc_hosts(),
        |reading| opener.existing(reading),
    );
    page_only_for_a_file(resolution, |path| opener.is_file(path))
}

/// What a click asks of [`resolve_path_link`].
#[derive(Debug, Clone, Copy)]
pub struct ResolveAs {
    /// Several files found are offered to pick among, as
    /// [`resolve_link_choices`] does, rather than the first opened.
    pub choices: bool,
    /// The link is a Markdown `[label](target)`, whose target may be
    /// relative to the Markdown file's own folder.
    pub markdown: bool,
}

/// [`resolve_link`] or [`resolve_link_choices`] as `ask` says, then, for a
/// Markdown link none of whose readings exists, the files of the session's
/// repos whose paths end as its target does. Touches the file system, the
/// network and git, so it runs off the UI thread.
#[must_use]
pub fn resolve_path_link(
    candidates: &[TerminalLinkCandidate],
    base_dirs: &[String],
    ui_dir: Option<&Path>,
    opener: &dyn Opener,
    ask: ResolveAs,
) -> Resolution {
    let resolution = if ask.choices {
        resolve_link_choices(candidates, base_dirs, ui_dir, opener)
    } else {
        resolve_link(candidates, base_dirs, ui_dir, opener)
    };
    if !ask.markdown || !matches!(resolution, Resolution::NotFound(_)) {
        return resolution;
    }
    // A reading that is there, readable or not, is the file the link means.
    // The hosts were checked above: an unknown one ends in `Refused`.
    let present = candidates
        .iter()
        .flat_map(|candidate| readings(&candidate.path, base_dirs))
        .find_map(|reading| opener.existing(&reading));
    match present {
        Some(Err(err)) => Resolution::NotFound(err),
        Some(Ok(_)) => resolution,
        None => {
            tracked::by_ending(candidates, base_dirs, opener, ask.choices).unwrap_or(resolution)
        }
    }
}

/// `resolution`, but a page that `is_file` says is no file — a folder named
/// like a page — opens as a plain path, as it did before pages.
fn page_only_for_a_file(resolution: Resolution, is_file: impl Fn(&Path) -> bool) -> Resolution {
    match resolution {
        Resolution::Open(action) => Resolution::Open(without_a_page_for_a_folder(action, &is_file)),
        Resolution::Several(actions) => Resolution::Several(
            actions
                .into_iter()
                .map(|action| without_a_page_for_a_folder(action, &is_file))
                .collect(),
        ),
        other => other,
    }
}

/// `action`, but a page that `is_file` says is no file opens as a plain path.
fn without_a_page_for_a_folder(action: OpenAction, is_file: &impl Fn(&Path) -> bool) -> OpenAction {
    match action {
        OpenAction::Page { path, .. } if !is_file(&path) => OpenAction::DefaultApp(path),
        other => other,
    }
}

/// Which of a path link's `candidates` exists under `base_dirs`: the index
/// of the first that does. A candidate with a reading on a network host
/// that [`resolve_link`] would refuse is passed over without a lookup. Touches
/// the file system, so it runs off the UI thread.
#[must_use]
pub fn first_existing_candidate(
    candidates: &[TerminalLinkCandidate],
    base_dirs: &[String],
    ui_dir: Option<&Path>,
    opener: &dyn Opener,
) -> Option<usize> {
    candidates.iter().position(|candidate| {
        let readings = readings(&candidate.path, base_dirs);
        let refused = refused_host(
            readings.iter(),
            || ui_dir.map_or_default(load_unc_hosts),
            || opener.mapped_unc_hosts(),
        );
        refused.is_none()
            && matches!(
                first_existing(&readings, &mut |reading: &Path| opener.existing(reading)),
                Some(Ok(_))
            )
    })
}

/// The reading of the first of `candidates` that exists under `base_dirs`,
/// as [`readings`] built it (a base dir joined with the link's path, or the
/// absolute path itself), not canonicalized, so a session folder reached
/// through a link or a mapped drive keeps that spelling. `None` when no
/// candidate exists; a candidate with a reading on a network host that
/// [`resolve_link`] would refuse is passed over as
/// [`first_existing_candidate`] does. Touches the file system, so it runs
/// off the UI thread.
#[must_use]
pub fn first_existing_reading(
    candidates: &[TerminalLinkCandidate],
    base_dirs: &[String],
    ui_dir: Option<&Path>,
    opener: &dyn Opener,
) -> Option<PathBuf> {
    let index = first_existing_candidate(candidates, base_dirs, ui_dir, opener)?;
    let candidate = candidates.get(index)?;
    readings(&candidate.path, base_dirs)
        .into_iter()
        .find(|reading| opener.existing(reading).is_some())
}

/// [`resolve_link`] with the listed and mapped host lookups and the
/// existence check named.
fn resolve_with(
    candidates: &[TerminalLinkCandidate],
    base_dirs: &[String],
    listed_hosts: impl FnOnce() -> Vec<String>,
    mapped_hosts: impl FnOnce() -> Vec<String>,
    mut existing: impl FnMut(&Path) -> Option<Result<PathBuf, String>>,
) -> Resolution {
    let all: Vec<Vec<PathBuf>> = candidates
        .iter()
        .map(|candidate| readings(&candidate.path, base_dirs))
        .collect();
    if let Some(host) = refused_host(all.iter().flatten(), listed_hosts, mapped_hosts) {
        return Resolution::Refused { host };
    }
    let mut last_error = "no path candidates to open".to_owned();
    for (candidate, readings) in candidates.iter().zip(&all) {
        match first_existing(readings, &mut existing) {
            Some(Ok(path)) => return Resolution::Open(open_action(candidate, path)),
            Some(Err(err)) => last_error = err,
            None => last_error = format!("path does not exist: {}", candidate.path),
        }
    }
    Resolution::NotFound(last_error)
}

/// [`resolve_link_choices`] with the listed and mapped host lookups and the
/// existence check named.
fn resolve_choices_with(
    candidates: &[TerminalLinkCandidate],
    base_dirs: &[String],
    listed_hosts: impl FnOnce() -> Vec<String>,
    mapped_hosts: impl FnOnce() -> Vec<String>,
    mut existing: impl FnMut(&Path) -> Option<Result<PathBuf, String>>,
) -> Resolution {
    let all: Vec<Vec<PathBuf>> = candidates
        .iter()
        .map(|candidate| readings(&candidate.path, base_dirs))
        .collect();
    if let Some(host) = refused_host(all.iter().flatten(), listed_hosts, mapped_hosts) {
        return Resolution::Refused { host };
    }
    let mut last_error = "no path candidates to open".to_owned();
    for (candidate, readings) in candidates.iter().zip(&all) {
        let found = existing_readings(readings, &mut existing);
        if found.paths.is_empty() {
            last_error = found
                .error
                .unwrap_or_else(|| format!("path does not exist: {}", candidate.path));
            continue;
        }
        let mut actions: Vec<OpenAction> = found
            .paths
            .into_iter()
            .map(|path| open_action(candidate, path))
            .collect();
        if actions.len() == 1 {
            return Resolution::Open(actions.remove(0));
        }
        return Resolution::Several(actions);
    }
    Resolution::NotFound(last_error)
}

/// One candidate's readings, checked against the disk.
struct Found {
    /// The files that exist, in reading order and each once: one file
    /// reached through two folders is one file.
    paths: Vec<PathBuf>,
    /// The error the first reading to give one reported, for a candidate
    /// that settles on it.
    error: Option<String>,
}

/// The files `readings` found, settled as a single open settles them: a
/// file in the first folder (the session's current one) wins alone, and so
/// does a reading that reports an error, each with no reading after it
/// looked at. Only a first hit in a later folder keeps looking, for the
/// files beside it; a later error there is passed over.
fn existing_readings(
    readings: &[PathBuf],
    existing: &mut impl FnMut(&Path) -> Option<Result<PathBuf, String>>,
) -> Found {
    let mut found = Found {
        paths: Vec::new(),
        error: None,
    };
    for (index, reading) in readings.iter().enumerate() {
        match existing(reading) {
            Some(Ok(path)) if index == 0 => {
                found.paths.push(path);
                return found;
            }
            Some(Err(err)) if found.paths.is_empty() => {
                found.error = Some(err);
                return found;
            }
            Some(Ok(path)) if !found.paths.contains(&path) => found.paths.push(path),
            _ => {}
        }
    }
    found
}

/// Every place `path` may be: itself when absolute, else joined to each of
/// `base_dirs` in turn. A relative path with no base dirs has none; it is
/// never read against the client's own working directory.
fn readings(path: &str, base_dirs: &[String]) -> Vec<PathBuf> {
    let requested = PathBuf::from(path);
    if requested.is_absolute() || unc_host(path).is_some() {
        return vec![requested];
    }
    base_dirs
        .iter()
        .filter(|dir| !dir.is_empty())
        .map(|dir| PathBuf::from(dir).join(&requested))
        .collect()
}

/// The UNC allowlist: the first network host among `readings` that is
/// neither listed nor mapped. It runs on every reading, a base dir joined
/// with the link's path included, before any of them is looked up, so a
/// session folder on an unknown host refuses every relative reading under
/// it. The listed hosts are only read, and the mapped drives only asked
/// about, when a reading is on a network host.
///
/// Known limit: a symlink or junction under an allowed folder that points at
/// a network share is followed by the existence check without this check
/// seeing the host it leads to.
fn refused_host<'a>(
    readings: impl Iterator<Item = &'a PathBuf>,
    listed_hosts: impl FnOnce() -> Vec<String>,
    mapped_hosts: impl FnOnce() -> Vec<String>,
) -> Option<String> {
    let known = |hosts: &[String], host: &str| hosts.iter().any(|h| h.eq_ignore_ascii_case(host));
    let hosts: Vec<String> = readings
        .filter_map(|reading| unc_host(&reading.to_string_lossy()).map(str::to_owned))
        .collect();
    if hosts.is_empty() {
        return None;
    }
    let listed = listed_hosts();
    let unlisted: Vec<String> = hosts
        .into_iter()
        .filter(|host| !known(&listed, host))
        .collect();
    if unlisted.is_empty() {
        return None;
    }
    let mapped = mapped_hosts();
    unlisted.into_iter().find(|host| !known(&mapped, host))
}

/// The first of `readings` that `existing` finds, canonicalized; `None` when
/// none exists.
fn first_existing(
    readings: &[PathBuf],
    existing: &mut impl FnMut(&Path) -> Option<Result<PathBuf, String>>,
) -> Option<Result<PathBuf, String>> {
    readings.iter().find_map(|reading| existing(reading))
}

/// How to open `path`, the resolved reading of `candidate`: at its line in
/// VS Code, as a page at its `?query` and/or `#fragment` when it is a web
/// page, at the heading its `#fragment` names when it is a Markdown file,
/// else in its default app, any suffix dropped.
fn open_action(candidate: &TerminalLinkCandidate, path: PathBuf) -> OpenAction {
    match (candidate.line, &candidate.suffix) {
        (Some(line), _) => OpenAction::VsCode {
            path,
            line,
            column: candidate.column,
        },
        (None, Some(suffix)) if is_web_page(&path) => OpenAction::Page {
            path,
            suffix: suffix.clone(),
        },
        (None, Some(suffix)) => match heading_anchor(&path, suffix) {
            Some(anchor) => OpenAction::Heading { path, anchor },
            None => OpenAction::DefaultApp(path),
        },
        (None, None) => OpenAction::DefaultApp(path),
    }
}

/// The heading slug `suffix`'s `#fragment` names on Markdown file `path`:
/// the text after the first `#`, any `?query` cut off, lower-cased as a
/// slug is. `None` for another file, a fragment that names a line, and an
/// empty fragment.
fn heading_anchor(path: &Path, suffix: &str) -> Option<String> {
    if !viewer_tab::is_markdown(&path.to_string_lossy()) || fragment_position(suffix).is_some() {
        return None;
    }
    let (_, fragment) = suffix.split_once('#')?;
    let anchor = fragment
        .split_once('?')
        .map_or(fragment, |(anchor, _)| anchor);
    (!anchor.is_empty()).then(|| anchor.to_lowercase())
}

/// The extensions of a file the browser opens as a web page.
const WEB_PAGE_EXTENSIONS: &[&str] = &["html", "htm", "xhtml"];

/// Whether `path` names a web page, by its extension in any case.
pub(crate) fn is_web_page(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            WEB_PAGE_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
}

/// The `file:` URL of `path` with `suffix` after it, as [`page_url_of`]
/// writes it for this OS.
#[cfg(any(windows, test))]
fn page_url(path: &Path, suffix: &str) -> String {
    page_url_of(&path.to_string_lossy(), suffix, cfg!(windows))
}

/// The `file:` URL [`page_url`] gives `path`, or `None` when `path` is not
/// valid UTF-8, whose URL could only be a lossy guess: such a page opens
/// at its top.
#[cfg(any(unix, test))]
fn browser_page_url(path: &Path, suffix: &str) -> Option<String> {
    path.to_str()
        .map(|text| page_url_of(text, suffix, cfg!(windows)))
}

/// The `file:` URL of the path `text`, its `\` turned to `/` when `windows`
/// says it is a Windows path, and every byte outside
/// `A-Z a-z 0-9 - . _ ~ / :` percent-encoded (a Unix name's `\` included),
/// with `suffix` after it as written but for its spaces, quotes, controls and
/// non-ASCII bytes, which are percent-encoded: the URL is always one
/// command-line token.
fn page_url_of(text: &str, suffix: &str, windows: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let text = if windows {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    };
    // A network path (`//host/share`) names its host after `file:`; any
    // other path is local, under `file:///`.
    let (mut url, rest) = match text.strip_prefix("//") {
        Some(network) => (String::from("file://"), network),
        None => (String::from("file:///"), text.trim_start_matches('/')),
    };
    let mut push = |byte: u8, keep: bool| {
        if keep {
            url.push(char::from(byte));
        } else {
            url.push('%');
            url.push(char::from(HEX[usize::from(byte >> 4)]));
            url.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    };
    for byte in rest.bytes() {
        push(
            byte,
            byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte),
        );
    }
    // The suffix stays as written but for what could end the URL's token
    // on a command line: a space, a quote, a control or a non-ASCII byte.
    for byte in suffix.bytes() {
        push(byte, byte.is_ascii_graphic() && byte != b'"');
    }
    url
}

/// The program and the raw argument text of the browser command line
/// `template`, with the bare `url` in place of its `%1` or `%L`, or after it
/// when it has neither; `None` when it names no program.
#[cfg(any(windows, test))]
fn browser_command(template: &str, url: &str) -> Option<(String, String)> {
    let template = template.trim();
    let (program, rest) = match template.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        None => template
            .split_once(char::is_whitespace)
            .unwrap_or((template, "")),
    };
    if program.is_empty() {
        return None;
    }
    let rest = rest.trim();
    // The placeholder takes the bare URL, as the shell substitutes it: a
    // registered `"%1"` keeps its own quotes, and Chromium's
    // `--single-argument %1` takes what follows verbatim, quotes included.
    let placeholder = ["%1", "%L", "%l"]
        .into_iter()
        .find(|placeholder| rest.contains(placeholder));
    let args = match placeholder {
        Some(placeholder) => rest.replace(placeholder, url),
        None if rest.is_empty() => url.to_owned(),
        None => format!("{rest} {url}"),
    };
    Some((program.to_owned(), args))
}

/// Opens the web page `path` at `suffix` in the browser registered for
/// `.html`, since the shell drops a `file:` URL's fragment when it opens the
/// file through its type; when that browser cannot be found or started, the
/// page opens at its top.
#[cfg(windows)]
fn open_page(path: &Path, suffix: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;

    let url = page_url(path, suffix);
    let launched = html_open_command().and_then(|template| {
        let (program, args) = browser_command(&template, &url)
            .ok_or_else(|| format!("no program in the browser command {template}"))?;
        Command::new(&program)
            .raw_arg(&args)
            .spawn()
            .map(drop)
            .map_err(|err| format!("start {program}: {err}"))
    });
    launched.or_else(|err| {
        tracing::warn!("could not open {url} in the browser, so the page opens at its top: {err}");
        shell_open(path.as_os_str()).map_err(|err| format!("open {}: {err}", path.display()))
    })
}

/// Opens the web page `path` at `suffix` in the default browser, since
/// `open` and `xdg-open` drop a `file:` URL's fragment when they open the
/// file through its type; when that browser cannot be found or started, or
/// `path` is not valid UTF-8, the page opens at its top.
#[cfg(unix)]
fn open_page(path: &Path, suffix: &str) -> Result<(), String> {
    let Some(url) = browser_page_url(path, suffix) else {
        tracing::warn!(
            "{} is not valid UTF-8, so the page opens at its top",
            path.display()
        );
        return shell_open(path.as_os_str())
            .map_err(|err| format!("open {}: {err}", path.display()));
    };
    page_unix::open_in_browser(&url).or_else(|err| {
        tracing::warn!("could not open {url} in the browser, so the page opens at its top: {err}");
        shell_open(path.as_os_str()).map_err(|err| format!("open {}: {err}", path.display()))
    })
}

/// Neither Windows nor Unix: the page opens at its top, `suffix` dropped.
#[cfg(not(any(windows, unix)))]
fn open_page(path: &Path, _suffix: &str) -> Result<(), String> {
    shell_open(path.as_os_str()).map_err(|err| format!("open {}: {err}", path.display()))
}

/// The command line Windows runs to open a `.html` file.
#[cfg(windows)]
fn html_open_command() -> Result<String, String> {
    use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_COMMAND, AssocQueryStringW};
    use windows::core::{PWSTR, w};

    let mut buffer = vec![0_u16; 2048];
    let mut len = u32::try_from(buffer.len()).map_err(|err| err.to_string())?;
    // SAFETY: both strings are static NUL-terminated literals, and `buffer`
    // holds the `len` characters the call may write and outlives it.
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_COMMAND,
            w!(".html"),
            w!("open"),
            Some(PWSTR(buffer.as_mut_ptr())),
            &raw mut len,
        )
    }
    .ok()
    .map_err(|err| format!("look up the .html open command: {err}"))?;
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    Ok(String::from_utf16_lossy(
        buffer.get(..end).unwrap_or_default(),
    ))
}

/// `reading` canonicalized when it exists on disk.
fn existing_on_disk(reading: &Path) -> Option<Result<PathBuf, String>> {
    if !reading.exists() {
        return None;
    }
    Some(
        reading
            .canonicalize()
            .map(|resolved| simplify_path(&resolved))
            .map_err(|err| format!("canonicalize {}: {err}", reading.display())),
    )
}

/// Strips the Windows verbatim (`\\?\`) prefix `canonicalize` puts on every
/// path, which VS Code and its language servers mishandle. The daemon has
/// its own copy in `crates/daemon/src/paths.rs`.
#[must_use]
pub fn simplify_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.chars().nth(1) == Some(':')
        {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// The VS Code commands to try, in order: `code.cmd` then `code.exe` on
/// `PATH`, then the usual install folders. On macOS, `code` on `PATH` and
/// then the app bundles a Finder launch's `PATH` leaves out.
fn vscode_commands() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut commands = Vec::new();
        commands.extend(["code.cmd", "code.exe"].into_iter().filter_map(on_path));
        for (env_name, suffix) in [
            ("LOCALAPPDATA", r"Programs\Microsoft VS Code\Code.exe"),
            (
                "LOCALAPPDATA",
                r"Programs\Microsoft VS Code Insiders\Code - Insiders.exe",
            ),
            ("PROGRAMFILES", r"Microsoft VS Code\Code.exe"),
            ("PROGRAMFILES(X86)", r"Microsoft VS Code\Code.exe"),
        ] {
            if let Ok(root) = std::env::var(env_name)
                && !root.is_empty()
            {
                commands.push(PathBuf::from(root).join(suffix));
            }
        }
        commands
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME");
        macos_vscode_commands(home.as_deref().map(Path::new))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        vec![PathBuf::from("code")]
    }
}

/// The VS Code commands a macOS launch can find, in order: `code` on `PATH`,
/// the system-wide app bundle, the user's own `~/Applications` bundle when
/// `home` is known, then the system-wide Insiders bundle. A client launched
/// from Finder inherits launchd's minimal `PATH`, which holds none of the
/// bundles' `bin` folders, so the bundles are named outright.
#[cfg(any(target_os = "macos", test))]
fn macos_vscode_commands(home: Option<&Path>) -> Vec<PathBuf> {
    const IN_BUNDLE: &str = "Applications/Visual Studio Code.app/Contents/Resources/app/bin/code";
    let mut commands = vec![PathBuf::from("code"), Path::new("/").join(IN_BUNDLE)];
    if let Some(home) = home {
        commands.push(home.join(IN_BUNDLE));
    }
    commands.push(PathBuf::from(
        "/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code-insiders",
    ));
    commands
}

/// `name` in the first folder on `PATH` that holds it.
#[cfg(windows)]
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Launches the first VS Code command that starts, at `path:line:column`.
/// A command that is not there is skipped; `code.cmd` goes through the
/// standard library's batch-file quoting, which refuses an argument it
/// cannot pass safely, and that refusal is a failure like any other.
fn spawn_vscode(path: &Path, line: u32, column: u32) -> Result<(), OpenFailure> {
    let target = format!("{}:{}:{}", path.display(), line.max(1), column.max(1));
    let mut failure = None;
    for command in vscode_commands() {
        let mut child = Command::new(&command);
        child.arg("-g").arg(&target);
        no_window(&mut child);
        match child.spawn() {
            Ok(_) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => failure = Some(format!("{}: {err}", command.display())),
        }
    }
    Err(failure.map_or(OpenFailure::VsCodeNotFound, |err| {
        OpenFailure::Failed(format!("failed to launch VS Code ({err})"))
    }))
}

/// Launches the first VS Code command that starts, with `paths[0]` as the
/// window's folder and every other path added to it (`--add`).
fn spawn_vscode_paths(paths: &[PathBuf]) -> Result<(), OpenFailure> {
    let Some((first, rest)) = paths.split_first() else {
        return Err(OpenFailure::Failed(
            "no folder to open in VS Code".to_owned(),
        ));
    };
    let mut failure = None;
    for command in vscode_commands() {
        let mut child = Command::new(&command);
        child.arg(first);
        for path in rest {
            child.arg("--add").arg(path);
        }
        no_window(&mut child);
        match child.spawn() {
            Ok(_) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => failure = Some(format!("{}: {err}", command.display())),
        }
    }
    Err(failure.map_or(OpenFailure::VsCodeNotFound, |err| {
        OpenFailure::Failed(format!("failed to launch VS Code ({err})"))
    }))
}

/// Keeps a console child from flashing a console window.
#[cfg(windows)]
fn no_window(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn no_window(_: &mut Command) {}

#[cfg(windows)]
fn open_folder(path: &Path) -> Result<(), String> {
    let mut explorer = Command::new("explorer.exe");
    explorer.arg(path);
    no_window(&mut explorer);
    explorer
        .spawn()
        .map(drop)
        .map_err(|err| format!("open {} in Explorer: {err}", path.display()))
}

#[cfg(not(windows))]
fn open_folder(path: &Path) -> Result<(), String> {
    shell_open(path.as_os_str()).map_err(|err| format!("open {}: {err}", path.display()))
}

/// Opens Explorer on `path`'s folder with `path` selected.
#[cfg(windows)]
fn reveal_in_folder(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
    let mut explorer = Command::new("explorer.exe");
    // Explorer parses `/select,"<path>"` itself; the standard quoting would
    // wrap the whole switch in quotes, which it does not read as a switch.
    explorer.raw_arg(format!("/select,\"{}\"", path.display()));
    no_window(&mut explorer);
    explorer
        .spawn()
        .map(drop)
        .map_err(|err| format!("show {} in Explorer: {err}", path.display()))
}

/// `open -R <path>`: Finder opens `path`'s folder with `path` selected.
#[cfg(target_os = "macos")]
fn reveal_command(path: &Path) -> Command {
    let mut command = Command::new("open");
    command.arg("-R").arg(path);
    command
}

#[cfg(target_os = "macos")]
fn reveal_in_folder(path: &Path) -> Result<(), String> {
    reveal_command(path)
        .spawn()
        .map(drop)
        .map_err(|err| format!("show {}: {err}", path.display()))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn reveal_in_folder(path: &Path) -> Result<(), String> {
    let folder = path.parent().unwrap_or(path);
    shell_open(folder.as_os_str()).map_err(|err| format!("show {}: {err}", path.display()))
}

/// Holds this thread in a single-threaded COM apartment for a shell call,
/// as `ShellExecuteEx` asks of its callers, and leaves it on drop when it
/// entered one.
#[cfg(windows)]
struct ComApartment {
    entered: bool,
}

#[cfg(windows)]
impl ComApartment {
    fn enter() -> Self {
        use windows::Win32::System::Com::{
            COINIT, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
        };
        let flags = COINIT(COINIT_APARTMENTTHREADED.0 | COINIT_DISABLE_OLE1DDE.0);
        // SAFETY: the reserved argument is null and the flags are valid; a
        // success is balanced by `CoUninitialize` in `drop`.
        let result = unsafe { CoInitializeEx(None, flags) };
        if result.is_err() {
            tracing::debug!(
                ?result,
                "COM stays in the apartment this thread already has"
            );
        }
        Self {
            entered: result.is_ok(),
        }
    }
}

#[cfg(windows)]
impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: balances the successful `CoInitializeEx` in `enter`,
            // on the same thread.
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

/// `text` as a NUL-terminated wide string.
#[cfg(windows)]
fn wide(text: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt as _;
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Whether Windows counts files of type `extension` (`.exe`) a risk to open,
/// by `AssocIsDangerous`: its own list, the type's `FTA_AlwaysUnsafe` flag
/// and whether Safer calls the type executable.
#[cfg(windows)]
fn dangerous_file_type(extension: &str) -> bool {
    use windows::Win32::UI::Shell::AssocIsDangerous;
    use windows::core::PCWSTR;
    let extension = wide(OsStr::new(extension));
    // SAFETY: a NUL-terminated wide string that outlives the call.
    unsafe { AssocIsDangerous(PCWSTR(extension.as_ptr())) }.as_bool()
}

#[cfg(not(windows))]
fn dangerous_file_type(_: &str) -> bool {
    false
}

/// Which registry view a URL scheme's class key is looked up in.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClassRoot {
    /// `HKEY_CURRENT_USER`, the user's own classes.
    User,
    /// `HKEY_CLASSES_ROOT`, the merged view of the user's and the machine's
    /// classes.
    Machine,
}

/// Whether URL scheme `scheme` is registered: the per-user class
/// `HKCU\Software\Classes\<scheme>` is asked first through `lookup`, then
/// `HKCR\<scheme>`, and either key's presence is enough. `lookup` answers
/// whether a class key exists, so a test needs no registry.
#[cfg(any(windows, test))]
fn scheme_registered_by(scheme: &str, mut lookup: impl FnMut(ClassRoot, &str) -> bool) -> bool {
    lookup(ClassRoot::User, &format!("Software\\Classes\\{scheme}"))
        || lookup(ClassRoot::Machine, scheme)
}

/// Whether Windows has `scheme` registered, read-only.
#[cfg(windows)]
fn scheme_registered(scheme: &str) -> bool {
    scheme_registered_by(scheme, class_key_exists)
}

/// Whether macOS has an app to open a `scheme:` URL, read-only: Launch
/// Services' answer through `NSWorkspace`, the default handler's app or none.
/// A scheme `NSURL` cannot parse counts as unregistered.
#[cfg(target_os = "macos")]
fn scheme_registered(scheme: &str) -> bool {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};
    NSURL::URLWithString(&NSString::from_str(&format!("{scheme}:"))).is_some_and(|url| {
        NSWorkspace::sharedWorkspace()
            .URLForApplicationToOpenURL(&url)
            .is_some()
    })
}

/// No OS but Windows and macOS answers which app a scheme opens, so none
/// answers for one.
#[cfg(all(not(windows), not(target_os = "macos")))]
fn scheme_registered(_scheme: &str) -> bool {
    false
}

/// Whether Windows has the class key `path` under `root`; a key that cannot
/// be opened, for any reason, counts as absent.
#[cfg(windows)]
fn class_key_exists(root: ClassRoot, path: &str) -> bool {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW,
    };
    use windows::core::PCWSTR;

    let root = match root {
        ClassRoot::User => HKEY_CURRENT_USER,
        ClassRoot::Machine => HKEY_CLASSES_ROOT,
    };
    let key_name = wide(OsStr::new(path));
    let mut key = HKEY(std::ptr::null_mut());
    // SAFETY: the subkey is a NUL-terminated wide string that outlives the
    // call, which writes the opened handle into `key`.
    let opened = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(key_name.as_ptr()),
            None,
            KEY_READ,
            &raw mut key,
        )
    };
    if opened.is_err() {
        return false;
    }
    // SAFETY: `key` was opened above and is closed exactly once, here.
    let closed = unsafe { RegCloseKey(key) };
    if closed.is_err() {
        tracing::warn!("closing the registry key {path} failed: {closed:?}");
    }
    true
}

/// Opens `target`, a file or a URL, through `ShellExecuteExW` with no verb,
/// which runs the type's default action and, for a type with none, the
/// "open with" picker. `SEE_MASK_NOASYNC` makes it finish the launch before
/// it returns, since this background thread leaves its COM apartment right
/// after and runs no message loop to finish it later.
#[cfg(windows)]
fn shell_open(target: &OsStr) -> Result<(), String> {
    use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    let file = wide(target);
    let size = u32::try_from(size_of::<SHELLEXECUTEINFOW>())
        .map_err(|err| format!("SHELLEXECUTEINFOW size: {err}"))?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size,
        fMask: SEE_MASK_NOASYNC,
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let _apartment = ComApartment::enter();
    // SAFETY: `info` is sized and zeroed but for its file, a NUL-terminated
    // wide string that outlives the call; a null verb is the default action.
    unsafe { ShellExecuteExW(&raw mut info) }.map_err(|err| err.to_string())
}

#[cfg(not(windows))]
fn shell_open(target: &OsStr) -> Result<(), String> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(program)
        .arg(target)
        .spawn()
        .map(drop)
        .map_err(|err| err.to_string())
}

/// The host of every drive letter mapped to a network share right now.
#[cfg(windows)]
fn mapped_unc_hosts() -> Vec<String> {
    use windows::Win32::Foundation::NO_ERROR;
    use windows::Win32::NetworkManagement::WNet::WNetGetConnectionW;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows::core::{PCWSTR, PWSTR};
    const DRIVE_REMOTE: u32 = 4;

    // SAFETY: takes nothing; returns a bit mask of the drive letters.
    let drives = unsafe { GetLogicalDrives() };
    let mut hosts = Vec::new();
    for (bit, letter) in ('A'..='Z').enumerate() {
        if drives & (1 << bit) == 0 {
            continue;
        }
        let root = wide(OsStr::new(&format!("{letter}:\\")));
        // SAFETY: a NUL-terminated wide string that outlives the call.
        if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_REMOTE {
            continue;
        }
        let local = wide(OsStr::new(&format!("{letter}:")));
        let mut remote = vec![0_u16; 1024];
        let mut len = u32::try_from(remote.len()).unwrap_or(0);
        // SAFETY: `remote` holds `len` wide characters, and it and `local`
        // outlive the call.
        let status = unsafe {
            WNetGetConnectionW(
                PCWSTR(local.as_ptr()),
                Some(PWSTR(remote.as_mut_ptr())),
                &raw mut len,
            )
        };
        if status != NO_ERROR {
            tracing::debug!(%letter, ?status, "network drive has no live connection");
            continue;
        }
        let end = remote.iter().position(|c| *c == 0).unwrap_or(remote.len());
        let unc = String::from_utf16_lossy(remote.get(..end).unwrap_or_default());
        if let Some(host) = unc_host(&unc) {
            hosts.push(host.to_owned());
        }
    }
    hosts
}

#[cfg(not(windows))]
fn mapped_unc_hosts() -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, PoisonError};

    use protocol::{RepoEntry, SessionSnapshot, WorkspaceEntry};
    use serde_json::json;

    use super::{
        ClassRoot, JobOutcome, OpenAction, OpenFailure, OpenJob, Opener, Resolution, VsCodeTarget,
        base_dirs, browser_command, browser_page_url, copy_path, existing_on_disk, linear_app_url,
        macos_vscode_commands, open_action, opener_for, page_only_for_a_file, page_url,
        page_url_of, repo_folder, resolve_choices_with, resolve_with, runs_code,
        scheme_registered_by, simplify_path, unc_host, validate_http_url, validate_linear_url,
        workspace_vscode_target,
    };
    use crate::links::TerminalLinkCandidate;
    use crate::temp_dir::TempDir;

    impl TempDir {
        fn base(&self) -> Vec<String> {
            vec![self.0.to_string_lossy().into_owned()]
        }

        /// Writes `name` under the folder; returns its resolved path.
        fn file(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            let parent = path.parent().expect("a file has a parent folder");
            fs::create_dir_all(parent).expect("create the file's folder");
            fs::write(&path, "x\n").expect("write the file");
            simplify_path(&path.canonicalize().expect("canonicalize the file"))
        }
    }

    /// An opener whose only answer is which file types Windows calls a
    /// risk; everything else is out of these tests' reach.
    struct DangerousTypes(&'static [&'static str]);

    impl Opener for DangerousTypes {
        fn url(&self, _: &str) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn scheme_registered(&self, _: &str) -> bool {
            false
        }

        fn linear_app(&self, _: &str) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn vscode(&self, _: &Path, _: u32, _: u32) -> Result<(), OpenFailure> {
            Err(OpenFailure::VsCodeNotFound)
        }

        fn vscode_folder(&self, _: &[PathBuf]) -> Result<(), OpenFailure> {
            Err(OpenFailure::VsCodeNotFound)
        }

        fn vscode_workspace(&self, _: &Path) -> Result<(), OpenFailure> {
            Err(OpenFailure::VsCodeNotFound)
        }

        fn default_app(&self, _: &Path) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn page(&self, _: &Path, _: &str) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn reveal(&self, _: &Path) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn mapped_unc_hosts(&self) -> Vec<String> {
            Vec::new()
        }

        fn is_dangerous_type(&self, extension: &str) -> bool {
            self.0
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        }

        fn existing(&self, _: &Path) -> Option<Result<PathBuf, String>> {
            None
        }

        fn path_exists(&self, _: &Path) -> bool {
            true
        }

        fn repo_files(&self, _: &Path) -> Option<(PathBuf, Vec<String>)> {
            None
        }

        fn is_file(&self, _: &Path) -> bool {
            true
        }
    }

    fn candidate(path: &str, line: Option<u32>, column: Option<u32>) -> TerminalLinkCandidate {
        TerminalLinkCandidate {
            path: path.to_owned(),
            line,
            column,
            suffix: None,
        }
    }

    /// A reading cut off before `suffix`, a `?query` and/or `#fragment`.
    fn cut(path: &str, suffix: &str) -> TerminalLinkCandidate {
        TerminalLinkCandidate {
            suffix: Some(suffix.to_owned()),
            ..candidate(path, None, None)
        }
    }

    fn hosts(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// An existence check that finds every reading, and records each one it
    /// was asked about.
    fn found(
        calls: &RefCell<Vec<PathBuf>>,
    ) -> impl FnMut(&Path) -> Option<Result<PathBuf, String>> {
        move |reading| {
            calls.borrow_mut().push(reading.to_path_buf());
            Some(Ok(reading.to_path_buf()))
        }
    }

    /// `candidates` resolved on the real disk, with no network host listed
    /// or mapped.
    fn on_disk(candidates: &[TerminalLinkCandidate], base_dirs: &[String]) -> Resolution {
        resolve_with(candidates, base_dirs, Vec::new, Vec::new, existing_on_disk)
    }

    /// `path` resolved on the real disk under `base_dirs`, as a file for its
    /// default app.
    fn file_on_disk(path: &str, base_dirs: &[String]) -> Result<PathBuf, String> {
        match on_disk(&[candidate(path, None, None)], base_dirs) {
            Resolution::Open(OpenAction::DefaultApp(path)) => Ok(path),
            other => Err(format!("{other:?}")),
        }
    }

    fn repo_at(id: &str, path: &str) -> RepoEntry {
        serde_json::from_value(json!({ "id": id, "name": id, "path": path })).expect("repo fixture")
    }

    fn workspace_with(id: &str, members: &[&str], linked: Option<&str>) -> WorkspaceEntry {
        serde_json::from_value(json!({
            "id": id, "name": id, "member_repo_ids": members,
            "linked_vscode_workspace": linked,
        }))
        .expect("workspace fixture")
    }

    #[test]
    fn a_cloaked_windows_opener_launches_nothing() {
        let missing = std::env::temp_dir().join("rustling-tulip-cloaked-opener-does-not-exist");
        let opener = opener_for(true);
        assert_eq!(opener.default_app(&missing), Ok(()));
        assert_eq!(opener.reveal(&missing), Ok(()));
    }

    #[test]
    fn a_cloaked_windows_opener_still_reads_the_file_system() {
        let dir = TempDir::new("cloaked-opener");
        let file = dir.file("kept.txt");
        assert!(opener_for(true).path_exists(&file));
    }

    #[test]
    fn a_repo_opens_its_own_folder() {
        let repos = [repo_at("r1", "D:/src/r1"), repo_at("r2", "D:/src/r2")];
        assert_eq!(repo_folder(&repos, "r1"), Some(PathBuf::from("D:/src/r1")));
        assert_eq!(repo_folder(&repos, "gone"), None);
        assert_eq!(
            repo_folder(&[repo_at("blank", "  ")], "blank"),
            None,
            "a blank path names no folder"
        );
    }

    #[test]
    fn a_linked_workspace_opens_its_file() {
        let repos = [repo_at("r1", "D:/src/r1")];
        let workspaces = [workspace_with(
            "w1",
            &["r1"],
            Some("D:/ws/my.code-workspace"),
        )];
        assert_eq!(
            workspace_vscode_target(&workspaces, &repos, "w1"),
            Some(VsCodeTarget::WorkspaceFile(PathBuf::from(
                "D:/ws/my.code-workspace"
            )))
        );
    }

    #[test]
    fn a_workspace_without_a_link_opens_member_folders_in_order() {
        let repos = [repo_at("r1", "D:/src/r1"), repo_at("r2", "D:/src/r2")];
        let workspaces = [workspace_with("w1", &["r2", "r1"], None)];
        assert_eq!(
            workspace_vscode_target(&workspaces, &repos, "w1"),
            Some(VsCodeTarget::Folders(vec![
                PathBuf::from("D:/src/r2"),
                PathBuf::from("D:/src/r1"),
            ]))
        );
    }

    #[test]
    fn a_missing_workspace_member_is_skipped() {
        let repos = [
            repo_at("r1", "D:/src/r1"),
            repo_at("blank", " "),
            repo_at("r2", "D:/src/r2"),
        ];
        let workspaces = [workspace_with("w1", &["gone", "r1", "blank", "r2"], None)];
        assert_eq!(
            workspace_vscode_target(&workspaces, &repos, "w1"),
            Some(VsCodeTarget::Folders(vec![
                PathBuf::from("D:/src/r1"),
                PathBuf::from("D:/src/r2"),
            ])),
            "only the members with a folder, in member order"
        );
    }

    #[test]
    fn a_workspace_with_no_resolvable_folder_has_no_target() {
        let repos = [repo_at("r1", "D:/src/r1")];
        let workspaces = [
            workspace_with("empty", &[], None),
            workspace_with("gone", &["missing"], None),
            workspace_with("blank-link", &["missing"], Some(" ")),
        ];
        for id in ["empty", "gone", "blank-link", "unknown"] {
            assert_eq!(
                workspace_vscode_target(&workspaces, &repos, id),
                None,
                "{id} names no target"
            );
        }
    }

    #[test]
    fn copy_path_is_the_repo_folder() {
        let repos = [repo_at("r1", "D:/src/r1")];
        assert_eq!(copy_path(&repos, "r1"), Some("D:/src/r1".to_owned()));
        assert_eq!(copy_path(&repos, "gone"), None);
    }

    #[test]
    fn urls_other_than_http_and_https_are_refused() {
        assert!(validate_http_url("https://example.com/path").is_ok());
        assert!(validate_http_url("HTTP://example.com/path").is_ok());
        assert!(validate_http_url("file:///C:/temp/a.txt").is_err());
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("https://example.com/a b").is_err());
        assert!(validate_http_url(" https://example.com").is_err());
        assert!(validate_http_url("https://example.com/\u{7}").is_err());
        assert!(validate_http_url("https://example.com/\n").is_err());
    }

    #[test]
    fn an_issue_web_address_becomes_the_apps_address() {
        assert_eq!(
            linear_app_url("https://linear.app/acme/issue/RT-12/some-title?x=1#c"),
            Some("linear://linear.app/acme/issue/RT-12/some-title?x=1#c".to_owned())
        );
        assert_eq!(
            linear_app_url("http://linear.app/acme/issue/RT-12"),
            Some("linear://linear.app/acme/issue/RT-12".to_owned())
        );
        assert_eq!(
            linear_app_url("https://example.com/acme/issue/RT-12"),
            None,
            "another site has no app address"
        );
        assert_eq!(
            linear_app_url("linear://linear.app/acme/issue/RT-12"),
            None,
            "an address already the app's is no web address"
        );
    }

    #[test]
    fn only_the_apps_own_addresses_reach_the_linear_app() {
        let app = "linear://linear.app/acme/issue/RT-12";
        assert_eq!(validate_linear_url(app), Ok(app));
        for refused in [
            "linear://evil.example/x",
            "https://linear.app/acme/issue/RT-12",
            "",
            "linear://linear.app/acme/issue/RT-1 2",
        ] {
            assert!(
                validate_linear_url(refused).is_err(),
                "{refused:?} is refused"
            );
        }
    }

    #[test]
    fn a_registered_scheme_is_read_from_the_users_classes_then_the_machines() {
        let asked = RefCell::new(Vec::new());
        let ask = |root: ClassRoot, path: &str| {
            asked.borrow_mut().push((root, path.to_owned()));
            root == ClassRoot::User
        };
        assert!(
            scheme_registered_by("linear", ask),
            "the user's own class is enough"
        );
        assert_eq!(
            asked.borrow().clone(),
            [(ClassRoot::User, "Software\\Classes\\linear".to_owned())],
            "the machine's view is not asked once the user's class is there"
        );

        let asked = RefCell::new(Vec::new());
        let ask = |root: ClassRoot, path: &str| {
            asked.borrow_mut().push((root, path.to_owned()));
            root == ClassRoot::Machine
        };
        assert!(
            scheme_registered_by("linear", ask),
            "a machine-wide install counts too"
        );
        assert_eq!(
            asked.borrow().clone(),
            [
                (ClassRoot::User, "Software\\Classes\\linear".to_owned()),
                (ClassRoot::Machine, "linear".to_owned()),
            ],
            "both views are asked, the user's first"
        );
        assert!(
            !scheme_registered_by("linear", |_, _| false),
            "no class key anywhere leaves the scheme unregistered"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_knows_the_https_scheme_and_not_a_made_up_one() {
        assert!(
            super::scheme_registered("https"),
            "a Mac always has a default browser for https"
        );
        assert!(
            !super::scheme_registered("rt-no-such-scheme-9f2c"),
            "no app opens a made-up scheme"
        );
    }

    #[test]
    fn a_relative_path_resolves_under_a_base_dir() {
        let root = TempDir::new("base");
        let expected = root.file("src/main.rs");
        let resolved = file_on_disk("src/main.rs", &root.base()).expect("resolves");
        assert_eq!(resolved, expected);
        assert!(
            !resolved.to_string_lossy().starts_with(r"\\?\"),
            "the verbatim prefix is stripped: {}",
            resolved.display()
        );
    }

    #[test]
    fn a_later_base_dir_is_tried_when_the_first_lacks_the_path() {
        let empty = TempDir::new("empty");
        let root = TempDir::new("second");
        let expected = root.file("notes.md");
        let dirs = [String::new(), empty.base().concat(), root.base().concat()];
        assert_eq!(file_on_disk("notes.md", &dirs), Ok(expected));
    }

    #[test]
    fn a_missing_path_does_not_resolve() {
        let root = TempDir::new("missing");
        assert_eq!(
            on_disk(&[candidate("missing.rs", None, None)], &root.base()),
            Resolution::NotFound("path does not exist: missing.rs".to_owned())
        );
        assert!(matches!(
            on_disk(&[], &root.base()),
            Resolution::NotFound(_)
        ));
    }

    #[test]
    fn with_no_base_dirs_a_relative_path_resolves_to_nothing() {
        let calls = RefCell::new(Vec::new());
        let resolution = resolve_with(
            &[candidate("Cargo.toml", None, None)],
            &[],
            Vec::new,
            Vec::new,
            found(&calls),
        );
        assert!(
            matches!(resolution, Resolution::NotFound(_)),
            "{resolution:?}"
        );
        assert_eq!(calls.borrow().len(), 0, "no reading to look up");
        assert!(
            Path::new("Cargo.toml").exists(),
            "the test runs where the path would exist"
        );
        assert!(
            matches!(
                on_disk(&[candidate("Cargo.toml", None, None)], &[]),
                Resolution::NotFound(_)
            ),
            "never read against the client's own folder"
        );
    }

    #[test]
    fn the_stitched_candidate_wins_when_it_exists() {
        let root = TempDir::new("stitched");
        let expected = root.file("notes-file.txt");
        root.file("notes-file.");
        let resolution = on_disk(
            &[
                candidate("notes-file.txt", None, None),
                candidate("notes-file.", None, None),
            ],
            &root.base(),
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(expected))
        );
    }

    #[test]
    fn the_fragment_opens_when_the_stitch_does_not_exist() {
        let root = TempDir::new("fragment");
        let expected = root.file("notes-file.txt");
        let resolution = on_disk(
            &[
                candidate("notes-file.txtdone", None, None),
                candidate("notes-file.txt", None, None),
            ],
            &root.base(),
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(expected))
        );
    }

    #[test]
    fn a_line_ref_routes_to_vscode() {
        let root = TempDir::new("lineref");
        let expected = root.file("main.rs");
        let resolution = on_disk(&[candidate("main.rs", Some(42), Some(7))], &root.base());
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::VsCode {
                path: expected,
                line: 42,
                column: Some(7),
            })
        );
    }

    #[test]
    fn an_absolute_path_ignores_the_base_dirs() {
        let root = TempDir::new("absolute");
        let expected = root.file("abs.txt");
        let other = TempDir::new("other");
        let absolute = expected.to_string_lossy().into_owned();
        assert_eq!(file_on_disk(&absolute, &other.base()), Ok(expected));
    }

    #[test]
    fn base_dirs_keep_the_first_of_each_folder_in_order() {
        let session: SessionSnapshot = serde_json::from_value(json!({
            "id": "s",
            "label": "s",
            "kind": "workspace",
            "members": [
                { "repo_id": "a", "repo_name": "a", "branch": "b", "worktree_path": "C:/wt/a" },
                { "repo_id": "b", "repo_name": "b", "branch": "b", "worktree_path": "" },
            ],
            "status": "idle",
            "mode": "interactive",
            "started_at": "2026-01-01T00:00:00Z",
            "exit_code": null,
            "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": null },
            "recent_actions": [],
            "agent": "claude",
            "current_cwd": "C:/wt/a",
            "worktree_paths": ["C:/wt/c", "C:/wt/a"],
        }))
        .expect("session fixture");
        assert_eq!(base_dirs(&session), ["C:/wt/a", "C:/wt/c"]);
    }

    #[test]
    fn executables_are_known_by_extension_in_any_case() {
        let no_windows_list = DangerousTypes(&[]);
        for name in [
            "run.bat",
            "RUN.BAT",
            "setup.exe",
            "tool.Ps1",
            "app.appref-ms",
            "deploy.application",
            "link.lnk",
            "site.url",
            "script.py",
            "install.sh",
            "Package.MSIX",
            "setting.settingcontent-ms",
        ] {
            assert!(
                runs_code(Path::new(name), &no_windows_list),
                "{name} asks first"
            );
        }
        for name in [
            "notes.md",
            "notes.txt",
            "main.rs",
            "bat",
            "archive.zip",
            "script.bat.txt",
        ] {
            assert!(
                !runs_code(Path::new(name), &no_windows_list),
                "{name} opens at once"
            );
        }
    }

    #[test]
    fn a_type_windows_calls_dangerous_asks_first() {
        let windows = DangerousTypes(&[".foo"]);
        assert!(runs_code(Path::new("thing.FOO"), &windows));
        assert!(!runs_code(Path::new("notes.txt"), &windows));
        assert!(!runs_code(Path::new("Makefile"), &windows));
    }

    #[cfg(windows)]
    #[test]
    fn windows_calls_exe_dangerous_and_txt_not() {
        assert!(super::dangerous_file_type(".exe"));
        assert!(!super::dangerous_file_type(".txt"));
    }

    #[test]
    fn a_unc_host_is_read_from_either_slash() {
        assert_eq!(unc_host(r"\\files\share\a.txt"), Some("files"));
        assert_eq!(unc_host("//files/share/a.txt"), Some("files"));
        assert_eq!(unc_host(r"\\files"), Some("files"));
        assert_eq!(unc_host(r"\\\share"), None);
        assert_eq!(unc_host(r"C:\files\a.txt"), None);
        assert_eq!(unc_host("docs/a.txt"), None);
    }

    #[test]
    fn a_host_behind_a_mapped_drive_is_allowed() {
        let calls = RefCell::new(Vec::new());
        let resolution = resolve_with(
            &[candidate(r"\\Files\share\a.txt", None, None)],
            &[],
            Vec::new,
            || hosts(&["files"]),
            found(&calls),
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(PathBuf::from(
                r"\\Files\share\a.txt"
            )))
        );
        assert_eq!(calls.borrow().len(), 1);
    }

    #[test]
    fn a_listed_host_is_allowed_without_asking_about_drives() {
        let calls = RefCell::new(Vec::new());
        let asked = Cell::new(false);
        let resolution = resolve_with(
            &[candidate("//nas/share/a.txt", None, None)],
            &[],
            || hosts(&["NAS"]),
            || {
                asked.set(true);
                Vec::new()
            },
            found(&calls),
        );
        assert!(matches!(resolution, Resolution::Open(_)), "{resolution:?}");
        assert_eq!(calls.borrow().len(), 1);
        assert!(!asked.get(), "a listed host needs no drive lookup");
    }

    #[test]
    fn an_unknown_host_is_refused_before_the_resolver() {
        let calls = RefCell::new(Vec::new());
        let resolution = resolve_with(
            &[
                candidate(r"\\evil\share\payload.txt", None, None),
                candidate(r"\\evil\share\pay", None, None),
            ],
            &[],
            || hosts(&["nas"]),
            || hosts(&["files"]),
            found(&calls),
        );
        assert_eq!(
            resolution,
            Resolution::Refused {
                host: "evil".to_owned()
            }
        );
        assert_eq!(
            calls.borrow().len(),
            0,
            "a refused host never reaches the resolver"
        );
    }

    #[test]
    fn a_relative_path_under_an_unknown_host_folder_is_refused() {
        let calls = RefCell::new(Vec::new());
        let resolution = resolve_with(
            &[candidate("docs/a.md", None, None)],
            &hosts(&[r"C:\work", r"\\evil\share"]),
            || hosts(&["nas"]),
            Vec::new,
            found(&calls),
        );
        assert_eq!(
            resolution,
            Resolution::Refused {
                host: "evil".to_owned()
            }
        );
        assert_eq!(
            calls.borrow().len(),
            0,
            "no reading is looked up, not even the local one"
        );
    }

    #[test]
    fn a_relative_path_under_an_allowed_host_folder_resolves() {
        let calls = RefCell::new(Vec::new());
        let resolution = resolve_with(
            &[candidate("docs/a.md", None, None)],
            &hosts(&[r"\\nas\share"]),
            || hosts(&["NAS"]),
            Vec::new,
            found(&calls),
        );
        let expected = PathBuf::from(r"\\nas\share").join("docs/a.md");
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(expected.clone()))
        );
        assert_eq!(*calls.borrow(), [expected]);
    }

    /// The two readings of a link that ends in a `#fragment`, as the detector
    /// builds them: the whole text, then the text cut at the `#`.
    #[cfg(windows)]
    fn fragment_candidates() -> [TerminalLinkCandidate; 2] {
        [
            candidate(r"X:\dir\index.html#q1", None, None),
            cut(r"X:\dir\index.html", "#q1"),
        ]
    }

    /// An existence check that finds only `target`.
    #[cfg(windows)]
    fn finds_only(target: &str) -> impl FnMut(&Path) -> Option<Result<PathBuf, String>> + '_ {
        move |reading: &Path| (reading == Path::new(target)).then(|| Ok(reading.to_path_buf()))
    }

    #[cfg(windows)]
    #[test]
    fn a_fragment_link_opens_the_file_before_the_hash() {
        let resolution = resolve_with(
            &fragment_candidates(),
            &[],
            Vec::new,
            Vec::new,
            finds_only(r"X:\dir\index.html"),
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::Page {
                path: PathBuf::from(r"X:\dir\index.html"),
                suffix: "#q1".to_owned(),
            })
        );
    }

    #[test]
    fn an_html_link_with_a_fragment_opens_as_a_page() {
        let path = PathBuf::from("X:/dir/index.HTML");
        assert_eq!(
            open_action(&cut(r"X:\dir\index.HTML", "#q1"), path.clone()),
            OpenAction::Page {
                path,
                suffix: "#q1".to_owned(),
            }
        );
    }

    #[test]
    fn an_html_link_with_an_explicit_line_and_a_fragment_opens_at_the_line() {
        let path = PathBuf::from("X:/dir/report.html");
        let reading = TerminalLinkCandidate {
            suffix: Some("#summary".to_owned()),
            ..candidate(r"X:\dir\report.html", Some(30), None)
        };
        assert_eq!(
            open_action(&reading, path.clone()),
            OpenAction::VsCode {
                path,
                line: 30,
                column: None,
            }
        );
    }

    #[test]
    fn a_markdown_link_with_a_heading_fragment_opens_at_the_heading() {
        let path = PathBuf::from("X:/dir/notes.md");
        assert_eq!(
            open_action(&cut(r"X:\dir\notes.md", "#intro"), path.clone()),
            OpenAction::Heading {
                path,
                anchor: "intro".to_owned(),
            }
        );
        let upper = PathBuf::from("X:/dir/README.MARKDOWN");
        assert_eq!(
            open_action(
                &cut(r"X:\dir\README.MARKDOWN", "?plain=1#Setup"),
                upper.clone()
            ),
            OpenAction::Heading {
                path: upper,
                anchor: "setup".to_owned(),
            },
            "any case of the extension, the query cut off, the slug lower-cased"
        );
        let empty = PathBuf::from("X:/dir/notes.md");
        assert_eq!(
            open_action(&cut(r"X:\dir\notes.md", "#"), empty.clone()),
            OpenAction::DefaultApp(empty),
            "an empty fragment is no anchor"
        );
    }

    #[test]
    fn a_markdown_link_with_a_line_fragment_is_not_a_heading() {
        let path = PathBuf::from("X:/dir/notes.md");
        assert_eq!(
            open_action(&cut(r"X:\dir\notes.md", "#L4"), path.clone()),
            OpenAction::DefaultApp(path),
            "a line fragment the candidate did not read as a line opens as before"
        );
    }

    #[test]
    fn a_text_file_with_a_fragment_is_not_a_heading() {
        let path = PathBuf::from("X:/dir/notes.txt");
        assert_eq!(
            open_action(&cut(r"X:\dir\notes.txt", "#intro"), path.clone()),
            OpenAction::DefaultApp(path)
        );
    }

    #[test]
    fn a_text_file_link_drops_its_fragment() {
        let path = PathBuf::from("X:/dir/notes.txt");
        assert_eq!(
            open_action(&cut(r"X:\dir\notes.txt", "#x"), path.clone()),
            OpenAction::DefaultApp(path)
        );
    }

    #[test]
    fn page_url_encodes_the_path_and_keeps_the_suffix() {
        assert_eq!(
            page_url_of(r"X:\a b\é.html", "#q1", true),
            "file:///X:/a%20b/%C3%A9.html#q1"
        );
        assert_eq!(
            page_url(Path::new("X:/p.html"), "?q=a b&c=\"é\"\t#/r:1%20"),
            "file:///X:/p.html?q=a%20b&c=%22%C3%A9%22%09#/r:1%20",
            "the suffix keeps its marks and loses whatever could end the token"
        );
    }

    #[test]
    fn page_url_encodes_a_unix_path() {
        assert_eq!(
            page_url(Path::new("/home/u/a b.html"), "#q1"),
            "file:///home/u/a%20b.html#q1"
        );
    }

    #[test]
    fn page_url_keeps_a_unix_backslash_in_the_name() {
        assert_eq!(
            page_url_of(r"/home/u/a\b.html", "#q1", false),
            "file:///home/u/a%5Cb.html#q1"
        );
        assert_eq!(
            page_url_of(r"X:\u\a.html", "#q1", true),
            "file:///X:/u/a.html#q1",
            "a Windows path's `\\` is its separator"
        );
    }

    #[test]
    fn a_non_utf8_path_opens_the_plain_file() {
        #[cfg(unix)]
        let name = {
            use std::os::unix::ffi::OsStringExt as _;
            std::ffi::OsString::from_vec(b"/home/u/a\xFF.html".to_vec())
        };
        #[cfg(windows)]
        let name = {
            use std::os::windows::ffi::OsStringExt as _;
            std::ffi::OsString::from_wide(&[0x58, 0x3A, 0x2F, 0xD800, 0x2E, 0x68])
        };
        assert_eq!(browser_page_url(Path::new(&name), "#q1"), None);
        assert_eq!(
            browser_page_url(Path::new("/home/u/a.html"), "#q1").as_deref(),
            Some(page_url(Path::new("/home/u/a.html"), "#q1").as_str())
        );
    }

    #[test]
    fn browser_command_replaces_the_placeholder() {
        assert_eq!(
            browser_command(
                r#""C:\B\b.exe" --single-argument %1"#,
                "file:///X:/p.html#q1"
            ),
            Some((
                r"C:\B\b.exe".to_owned(),
                "--single-argument file:///X:/p.html#q1".to_owned()
            ))
        );
    }

    #[test]
    fn browser_command_keeps_a_quoted_placeholders_own_quotes() {
        assert_eq!(
            browser_command(r#""C:\F\f.exe" -osint -url "%1""#, "file:///X:/p.html#q1"),
            Some((
                r"C:\F\f.exe".to_owned(),
                r#"-osint -url "file:///X:/p.html#q1""#.to_owned()
            ))
        );
    }

    #[test]
    fn a_folder_named_like_a_page_is_not_a_page() {
        let page = || {
            Resolution::Open(OpenAction::Page {
                path: PathBuf::from("X:/site.html"),
                suffix: "#q1".to_owned(),
            })
        };
        assert_eq!(
            page_only_for_a_file(page(), |_| false),
            Resolution::Open(OpenAction::DefaultApp(PathBuf::from("X:/site.html")))
        );
        assert_eq!(page_only_for_a_file(page(), |_| true), page());
    }

    #[test]
    fn browser_command_without_a_placeholder_appends_the_url() {
        assert_eq!(
            browser_command(r#""C:\B\b.exe" -new"#, "file:///X:/p.html"),
            Some((
                r"C:\B\b.exe".to_owned(),
                "-new file:///X:/p.html".to_owned()
            ))
        );
        assert_eq!(
            browser_command(r"C:\B\b.exe", "file:///X:/p.html"),
            Some((r"C:\B\b.exe".to_owned(), "file:///X:/p.html".to_owned()))
        );
        assert_eq!(
            browser_command(r#""C:\B\b.exe"#, "u"),
            None,
            "an unclosed quote"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_file_named_with_a_hash_opens_as_itself() {
        let resolution = resolve_with(
            &fragment_candidates(),
            &[],
            Vec::new,
            Vec::new,
            finds_only(r"X:\dir\index.html#q1"),
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(PathBuf::from(
                r"X:\dir\index.html#q1"
            )))
        );
    }

    #[test]
    fn a_local_path_needs_no_host_lookup() {
        let calls = RefCell::new(Vec::new());
        let listed = Cell::new(false);
        let mapped = Cell::new(false);
        let resolution = resolve_with(
            &[candidate("docs/a.md", None, None)],
            &hosts(&[r"C:\work"]),
            || {
                listed.set(true);
                Vec::new()
            },
            || {
                mapped.set(true);
                Vec::new()
            },
            found(&calls),
        );
        assert!(matches!(resolution, Resolution::Open(_)), "{resolution:?}");
        assert!(!listed.get(), "a local path reads no host list");
        assert!(!mapped.get(), "a local path needs no drive lookup");
    }

    /// The three session folders the choice tests resolve against: the
    /// current folder, then two worktrees.
    fn session_folders() -> Vec<String> {
        ["C:/cwd", "C:/a", "C:/b"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    /// An existence check over the paths in `there`, finding each as it was
    /// asked about and nothing else.
    fn only_at(there: &[&str]) -> impl FnMut(&Path) -> Option<Result<PathBuf, String>> {
        let there: Vec<PathBuf> = there.iter().map(PathBuf::from).collect();
        move |reading| {
            there
                .iter()
                .any(|known| known == reading)
                .then(|| Ok(reading.to_path_buf()))
        }
    }

    #[test]
    fn resolve_link_choices_lists_a_path_found_in_two_worktrees() {
        let resolution = resolve_choices_with(
            &[candidate("src/lib.rs", None, None)],
            &session_folders(),
            Vec::new,
            Vec::new,
            only_at(&[r"C:/a/src/lib.rs", r"C:/b/src/lib.rs"]),
        );
        assert_eq!(
            resolution,
            Resolution::Several(vec![
                OpenAction::DefaultApp(PathBuf::from(r"C:/a/src/lib.rs")),
                OpenAction::DefaultApp(PathBuf::from(r"C:/b/src/lib.rs")),
            ])
        );
    }

    #[test]
    fn resolve_link_choices_opens_the_current_folders_file_alone() {
        let resolution = resolve_choices_with(
            &[candidate("src/lib.rs", None, None)],
            &session_folders(),
            Vec::new,
            Vec::new,
            only_at(&[r"C:/cwd/src/lib.rs", r"C:/a/src/lib.rs", r"C:/b/src/lib.rs"]),
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(PathBuf::from(r"C:/cwd/src/lib.rs")))
        );
    }

    #[test]
    fn resolve_link_choices_opens_a_path_found_in_one_worktree() {
        let resolution = resolve_choices_with(
            &[candidate("src/lib.rs", None, None)],
            &session_folders(),
            Vec::new,
            Vec::new,
            only_at(&[r"C:/a/src/lib.rs"]),
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(PathBuf::from(r"C:/a/src/lib.rs")))
        );
    }

    #[test]
    fn resolve_link_choices_opens_one_file_reached_through_two_folders_once() {
        let shared = |reading: &Path| {
            (reading != Path::new(r"C:/cwd/src/lib.rs"))
                .then(|| Ok(PathBuf::from(r"C:/shared/lib.rs")))
        };
        let resolution = resolve_choices_with(
            &[candidate("src/lib.rs", None, None)],
            &session_folders(),
            Vec::new,
            Vec::new,
            shared,
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(PathBuf::from(r"C:/shared/lib.rs"))),
            "one file behind two folders is one file"
        );
    }

    #[test]
    fn resolve_link_choices_keeps_the_longest_candidate() {
        let resolution = resolve_choices_with(
            &[
                candidate("src/lib.rs", None, None),
                candidate("lib.rs", None, None),
            ],
            &session_folders(),
            Vec::new,
            Vec::new,
            only_at(&[r"C:/a/src/lib.rs", r"C:/a/lib.rs", r"C:/b/lib.rs"]),
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(PathBuf::from(r"C:/a/src/lib.rs"))),
            "the first candidate that exists wins, alone"
        );
    }

    #[test]
    fn resolve_link_choices_opens_an_absolute_path() {
        let every_folder = only_at(&[r"C:/x/y.txt", r"C:/cwd/C:/x/y.txt"]);
        let resolution = resolve_choices_with(
            &[candidate(r"C:/x/y.txt", None, None)],
            &session_folders(),
            Vec::new,
            Vec::new,
            every_folder,
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(PathBuf::from(r"C:/x/y.txt"))),
            "an absolute path has one reading"
        );
    }

    #[test]
    fn resolve_link_choices_reports_a_missing_path() {
        let resolution = resolve_choices_with(
            &[candidate("src/lib.rs", None, None)],
            &session_folders(),
            Vec::new,
            Vec::new,
            only_at(&[]),
        );
        assert_eq!(
            resolution,
            Resolution::NotFound("path does not exist: src/lib.rs".to_owned())
        );
    }

    /// The four session folders one choice test resolves against: the
    /// current folder, then three worktrees.
    fn four_folders() -> Vec<String> {
        ["C:/cwd", "C:/a", "C:/b", "C:/c"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    /// The reading in the session's current folder found unreadable, and
    /// every other reading found.
    fn unreadable(reading: &Path) -> Result<PathBuf, String> {
        if reading == Path::new(r"C:/cwd/src/lib.rs") {
            return Err("access denied".to_owned());
        }
        Ok(reading.to_path_buf())
    }

    /// An existence check finding a file in the first and third worktrees,
    /// which reports an error for the second worktree's reading.
    fn error_in_the_middle(reading: &Path) -> Option<Result<PathBuf, String>> {
        if reading == Path::new(r"C:/b/src/lib.rs") {
            return Some(Err("access denied".to_owned()));
        }
        [r"C:/a/src/lib.rs", r"C:/c/src/lib.rs"]
            .iter()
            .any(|known| reading == Path::new(known))
            .then(|| Ok(reading.to_path_buf()))
    }

    #[test]
    fn resolve_link_choices_does_not_look_past_a_current_folder_hit() {
        let calls = Cell::new(0usize);
        let all = |reading: &Path| {
            calls.set(calls.get() + 1);
            Some(Ok(reading.to_path_buf()))
        };
        let resolution = resolve_choices_with(
            &[candidate("src/lib.rs", None, None)],
            &session_folders(),
            Vec::new,
            Vec::new,
            all,
        );
        assert_eq!(
            resolution,
            Resolution::Open(OpenAction::DefaultApp(PathBuf::from(r"C:/cwd/src/lib.rs")))
        );
        assert_eq!(
            calls.get(),
            1,
            "the current folder's file is the only reading checked"
        );
    }

    #[test]
    fn resolve_link_choices_treats_an_unreadable_first_hit_as_resolve_with_does() {
        let unreadable_first = |reading: &Path| Some(unreadable(reading));
        let choices = resolve_choices_with(
            &[candidate("src/lib.rs", None, None)],
            &session_folders(),
            Vec::new,
            Vec::new,
            unreadable_first,
        );
        let single = resolve_with(
            &[candidate("src/lib.rs", None, None)],
            &session_folders(),
            Vec::new,
            Vec::new,
            unreadable_first,
        );
        assert_eq!(choices, single, "the same resolution a single open gives");
        assert_eq!(choices, Resolution::NotFound("access denied".to_owned()));
    }

    #[test]
    fn resolve_link_choices_ignores_a_later_error_among_worktree_hits() {
        let resolution = resolve_choices_with(
            &[candidate("src/lib.rs", None, None)],
            &four_folders(),
            Vec::new,
            Vec::new,
            error_in_the_middle,
        );
        assert_eq!(
            resolution,
            Resolution::Several(vec![
                OpenAction::DefaultApp(PathBuf::from(r"C:/a/src/lib.rs")),
                OpenAction::DefaultApp(PathBuf::from(r"C:/c/src/lib.rs")),
            ]),
            "a later error among the hits is ignored"
        );
    }

    #[cfg(windows)]
    #[test]
    fn simplify_path_strips_the_verbatim_prefixes() {
        assert_eq!(
            simplify_path(&PathBuf::from(r"\\?\C:\repo\src\main.rs")),
            PathBuf::from(r"C:\repo\src\main.rs")
        );
        assert_eq!(
            simplify_path(&PathBuf::from(r"\\?\UNC\server\share\file.txt")),
            PathBuf::from(r"\\server\share\file.txt")
        );
        assert_eq!(
            simplify_path(&PathBuf::from(r"\\?\Volume{abc}\file.txt")),
            PathBuf::from(r"\\?\Volume{abc}\file.txt")
        );
    }

    /// An opener on which the `gone` paths do not exist, recording every
    /// open it is asked for.
    struct GonePaths {
        gone: Vec<PathBuf>,
        asked: Mutex<Vec<String>>,
    }

    impl GonePaths {
        fn new(gone: &[&str]) -> Self {
            Self {
                gone: gone.iter().map(PathBuf::from).collect(),
                asked: Mutex::new(Vec::new()),
            }
        }

        fn ask(&self, what: String) {
            self.asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(what);
        }

        fn asked(&self) -> Vec<String> {
            self.asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    impl Opener for GonePaths {
        fn url(&self, url: &str) -> Result<(), String> {
            self.ask(format!("url {url}"));
            Ok(())
        }

        fn scheme_registered(&self, _: &str) -> bool {
            false
        }

        fn linear_app(&self, url: &str) -> Result<(), String> {
            self.ask(format!("linear_app {url}"));
            Ok(())
        }

        fn vscode(&self, path: &Path, _: u32, _: u32) -> Result<(), OpenFailure> {
            self.ask(format!("vscode {}", path.display()));
            Ok(())
        }

        fn vscode_folder(&self, paths: &[PathBuf]) -> Result<(), OpenFailure> {
            self.ask(format!("vscode_folder {paths:?}"));
            Ok(())
        }

        fn vscode_workspace(&self, path: &Path) -> Result<(), OpenFailure> {
            self.ask(format!("vscode_workspace {}", path.display()));
            Ok(())
        }

        fn default_app(&self, path: &Path) -> Result<(), String> {
            self.ask(format!("default_app {}", path.display()));
            Ok(())
        }

        fn page(&self, path: &Path, suffix: &str) -> Result<(), String> {
            self.ask(format!("page {}{suffix}", path.display()));
            Ok(())
        }

        fn reveal(&self, path: &Path) -> Result<(), String> {
            self.ask(format!("reveal {}", path.display()));
            Ok(())
        }

        fn mapped_unc_hosts(&self) -> Vec<String> {
            Vec::new()
        }

        fn is_dangerous_type(&self, _: &str) -> bool {
            false
        }

        fn existing(&self, _: &Path) -> Option<Result<PathBuf, String>> {
            None
        }

        fn path_exists(&self, path: &Path) -> bool {
            !self.gone.iter().any(|gone| gone == path)
        }

        fn is_file(&self, path: &Path) -> bool {
            self.path_exists(path)
        }

        fn repo_files(&self, _: &Path) -> Option<(PathBuf, Vec<String>)> {
            None
        }
    }

    #[test]
    fn an_open_job_for_a_missing_path_fails_without_calling_the_opener() {
        let gone = "D:/src/gone";
        let jobs = [
            OpenJob::Folder(PathBuf::from(gone)),
            OpenJob::VsCodeFolder(vec![PathBuf::from(gone)]),
            OpenJob::VsCodeWorkspace(PathBuf::from(gone)),
        ];
        for job in jobs {
            let opener = GonePaths::new(&[gone]);
            assert_eq!(
                job.run(&opener),
                Err(OpenFailure::Failed(
                    "D:/src/gone no longer exists".to_owned()
                )),
                "{job:?} fails naming the path"
            );
            assert_eq!(
                opener.asked(),
                Vec::<String>::new(),
                "{job:?} opens nothing"
            );
        }

        let opener = GonePaths::new(&[gone]);
        assert_eq!(
            OpenJob::Folder(PathBuf::from("D:/src/here")).run(&opener),
            Ok(JobOutcome::Opened),
            "a folder that exists still opens"
        );
        assert_eq!(opener.asked(), ["default_app D:/src/here"]);
    }

    #[test]
    fn an_open_job_drops_missing_member_folders_and_opens_the_rest() {
        let opener = GonePaths::new(&["D:/src/a", "D:/src/c"]);
        let job = OpenJob::VsCodeFolder(
            ["D:/src/a", "D:/src/b", "D:/src/c", "D:/src/d"]
                .map(PathBuf::from)
                .to_vec(),
        );
        assert_eq!(job.run(&opener), Ok(JobOutcome::Opened));
        assert_eq!(
            opener.asked(),
            [format!(
                "vscode_folder {:?}",
                [PathBuf::from("D:/src/b"), PathBuf::from("D:/src/d")]
            )],
            "only the members that exist open, in their order"
        );

        let opener = GonePaths::new(&["D:/src/a", "D:/src/b"]);
        let job = OpenJob::VsCodeFolder(["D:/src/a", "D:/src/b"].map(PathBuf::from).to_vec());
        assert_eq!(
            job.run(&opener),
            Err(OpenFailure::Failed("D:/src/a no longer exists".to_owned())),
            "with no member left the job fails naming the first"
        );
        assert_eq!(opener.asked(), Vec::<String>::new());
    }

    #[test]
    fn macos_vscode_commands_try_path_then_the_app_bundles() {
        const SYSTEM: &str = "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code";
        const INSIDERS: &str = "/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code-insiders";
        assert_eq!(
            macos_vscode_commands(Some(Path::new("/Users/u"))),
            vec![
                PathBuf::from("code"),
                PathBuf::from(SYSTEM),
                PathBuf::from(
                    "/Users/u/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"
                ),
                PathBuf::from(INSIDERS),
            ],
            "PATH first, then the system bundle, the user's own, then Insiders"
        );
        assert_eq!(
            macos_vscode_commands(None),
            vec![
                PathBuf::from("code"),
                PathBuf::from(SYSTEM),
                PathBuf::from(INSIDERS),
            ],
            "with no home there is no ~/Applications entry"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reveal_runs_open_with_select() {
        use std::ffi::OsStr;
        let command = super::reveal_command(Path::new("/Users/u/notes.txt"));
        assert_eq!(command.get_program(), OsStr::new("open"));
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [OsStr::new("-R"), OsStr::new("/Users/u/notes.txt")],
            "open -R selects the file itself, not just its folder"
        );
    }
}
