//! The browser an account's sign-in page opens in: which one, how it starts in
//! the account's own profile folder, and the check a sign-in address passes
//! first.
//!
//! The agent's CLI runs the tracer executable as its browser, which only writes
//! the address to a file in the run's scratch folder. The daemon reads it there
//! and starts the browser itself: a process of the login's own tree is in the
//! tracer's job and could be ended before the browser saved its cookies.
//!
//! The address is a secret-bearing value: no log line, error or message here
//! carries it.
use super::sign_in_profiles::{ProfileFolder, SignInProfiles};
use crate::server::Hub;
use agent_api::{AccountsFailure, AccountsService, LoginCapture, LoginCommand};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use tracing::{info, warn};

/// The variable that tells the tracer executable, run as the CLI's browser,
/// where to write the address (`crates/tracer/src/sign_in.rs`).
const SIGN_IN_FILE_VAR: &str = "RUSTLING_TULIP_SIGN_IN_FILE";

/// That file's name in the run's scratch folder.
const SIGN_IN_FILE: &str = "sign-in-address";

/// The longest sign-in address taken, in bytes.
const MAX_ADDRESS_BYTES: usize = 8 * 1024;

/// The failure code of a capture that found another account's login than the
/// one asked for.
pub(crate) const OTHER_ACCOUNT: &str = "other_account";

/// The browsers taken as Windows' default one, by executable stem.
#[cfg(any(windows, test))]
const KNOWN_STEMS: [&str; 6] = [
    "firefox", "msedge", "chrome", "brave", "vivaldi", "chromium",
];

/// Firefox's settings in a new profile: no welcome page, no question about the
/// default browser and no data-reporting notice before the sign-in page.
const FIREFOX_USER_JS: &str = "user_pref(\"browser.aboutwelcome.enabled\", false);
user_pref(\"browser.shell.checkDefaultBrowser\", false);
user_pref(\"datareporting.policy.dataSubmissionEnabled\", false);
";

/// A browser this daemon can start in a profile folder of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Browser {
    program: PathBuf,
    /// The executable's lower-case stem, as the profile map records it.
    stem: String,
}

impl Browser {
    pub(crate) fn at(program: PathBuf) -> Option<Self> {
        let stem = program.file_stem()?.to_str()?.to_lowercase();
        Some(Self { program, stem })
    }

    #[cfg(test)]
    pub(crate) fn stem(&self) -> &str {
        &self.stem
    }

    fn is_firefox(&self) -> bool {
        self.stem == "firefox"
    }

    /// The arguments that open `address` in the profile at `dir`.
    fn arguments(&self, dir: &Path, address: &str) -> Vec<OsString> {
        if self.is_firefox() {
            return vec![
                "-profile".into(),
                dir.into(),
                "-new-window".into(),
                address.into(),
            ];
        }
        let mut data_dir = OsString::from("--user-data-dir=");
        data_dir.push(dir);
        vec![
            data_dir,
            "--no-first-run".into(),
            "--no-default-browser-check".into(),
            "--new-window".into(),
            address.into(),
        ]
    }
}

/// Start `browser` on `page` in the profile `folder`, which exists. It is not
/// waited on: it outlives the login, and the daemon.
fn start_browser(browser: &Browser, folder: &ProfileFolder, page: &str) -> std::io::Result<()> {
    if folder.fresh && browser.is_firefox() {
        std::fs::write(folder.path.join("user.js"), FIREFOX_USER_JS)?;
    }
    let child = Command::new(&browser.program)
        .args(browser.arguments(&folder.path, page))
        .current_dir(&folder.path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    reap(child);
    Ok(())
}

/// Take the browser's exit off the async threads, so it leaves no zombie.
#[cfg(unix)]
fn reap(mut child: std::process::Child) {
    let reaper = std::thread::Builder::new()
        .name("sign-in-browser-reap".to_owned())
        .spawn(move || child.wait());
    if let Err(err) = reaper {
        warn!(%err, "the sign-in browser's exit will not be collected");
    }
}

/// Windows keeps nothing for a process no handle is open on.
#[cfg(not(unix))]
fn reap(child: std::process::Child) {
    drop(child);
}

/// The browser sign-in pages open in on this machine, if any: the default one
/// when it is Firefox or Chromium-based, else Edge.
#[cfg(windows)]
fn find_browser() -> Option<Browser> {
    pick_on_windows(default_https_program(), program_folders(), Path::is_file)
}

/// Edge, when this machine has it.
#[cfg(windows)]
fn find_edge() -> Option<Browser> {
    edge_under(program_folders(), Path::is_file)
}

/// Only Windows has a browser every machine comes with.
#[cfg(not(windows))]
fn find_edge() -> Option<Browser> {
    None
}

/// The two folders Edge may be installed under, likeliest first.
#[cfg(windows)]
fn program_folders() -> [Option<PathBuf>; 2] {
    ["ProgramFiles(x86)", "ProgramFiles"].map(|name| std::env::var_os(name).map(PathBuf::from))
}

/// [`find_browser`]'s choice, over the default browser's program, the two
/// program folders and what exists.
#[cfg(any(windows, test))]
fn pick_on_windows(
    default: Option<PathBuf>,
    program_files: [Option<PathBuf>; 2],
    exists: impl Fn(&Path) -> bool,
) -> Option<Browser> {
    default
        .filter(|program| exists(program))
        .and_then(Browser::at)
        .filter(|browser| KNOWN_STEMS.contains(&browser.stem.as_str()))
        .or_else(|| edge_under(program_files, exists))
}

/// The Edge under the first of `program_files` that has one, over what exists.
#[cfg(any(windows, test))]
fn edge_under(
    program_files: [Option<PathBuf>; 2],
    exists: impl Fn(&Path) -> bool,
) -> Option<Browser> {
    program_files
        .into_iter()
        .flatten()
        .map(|dir| {
            ["Microsoft", "Edge", "Application", "msedge.exe"]
                .iter()
                .fold(dir, |path, part| path.join(part))
        })
        .find(|program| exists(program))
        .and_then(Browser::at)
}

/// The program Windows opens an `https` address with.
#[cfg(windows)]
fn default_https_program() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    use windows::Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
    use windows::core::{PWSTR, w};

    let mut buffer = vec![0_u16; 2048];
    let mut len = u32::try_from(buffer.len()).ok()?;
    // SAFETY: both strings are static NUL-terminated literals, and `buffer`
    // holds the `len` characters the call may write and outlives it.
    let found = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_EXECUTABLE,
            w!("https"),
            w!("open"),
            Some(PWSTR(buffer.as_mut_ptr())),
            &raw mut len,
        )
    };
    if let Err(err) = found.ok() {
        warn!(%err, "could not look up the default browser");
        return None;
    }
    let end = buffer.iter().position(|&unit| unit == 0)?;
    Some(PathBuf::from(OsString::from_wide(buffer.get(..end)?)))
}

/// The browser sign-in pages open in on this machine: the first installed of
/// Chrome, Edge, Brave and Firefox.
#[cfg(target_os = "macos")]
fn find_browser() -> Option<Browser> {
    [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        "/Applications/Firefox.app/Contents/MacOS/firefox",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|program| program.is_file())
    .and_then(Browser::at)
}

/// No browser is started on any other system.
#[cfg(not(any(windows, target_os = "macos")))]
fn find_browser() -> Option<Browser> {
    None
}

/// A sign-in address that passed [`SignInAddress::check`].
pub(crate) struct SignInAddress(String);

impl std::fmt::Debug for SignInAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignInAddress").finish_non_exhaustive()
    }
}

impl SignInAddress {
    /// `raw` when it is an `https` address on one of `hosts` or a subdomain of
    /// one, with no user info and the default port; else why not, in words that
    /// hold nothing of it.
    fn check(raw: &[u8], hosts: &[String]) -> Result<Self, &'static str> {
        if raw.len() > MAX_ADDRESS_BYTES {
            return Err("it is too long");
        }
        let text = std::str::from_utf8(raw).map_err(|_| "it is not text")?;
        if text
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"')
        {
            return Err("it holds a blank, a control character or a quote");
        }
        let url = reqwest::Url::parse(text).map_err(|_| "it is not a URL")?;
        if url.scheme() != "https" || url.port().is_some() {
            return Err("it is not https on the default port");
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("it carries user info");
        }
        let on_a_listed_host = url.host_str().is_some_and(|host| {
            hosts.iter().any(|listed| {
                host.strip_suffix(listed.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
            })
        });
        if !on_a_listed_host {
            return Err("its host is not one the agent signs in on");
        }
        Ok(Self(text.to_owned()))
    }

    #[cfg(test)]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// What the sign-ins need of this machine; a test gives its own.
pub(crate) trait BrowserHost: Send + Sync {
    /// The program the agent's CLI runs as its browser.
    fn helper(&self) -> anyhow::Result<PathBuf>;

    /// The browser to start, if this machine has one.
    fn find(&self) -> Option<Browser>;

    /// Edge, where this machine has it to fall back on.
    fn edge(&self) -> Option<Browser>;

    /// Start `browser` on `address` in `folder`, which exists.
    fn start(
        &self,
        browser: &Browser,
        folder: &ProfileFolder,
        address: &SignInAddress,
    ) -> std::io::Result<()>;
}

/// This machine: the hub's tracer copy and the browsers installed.
pub(crate) struct SystemBrowsers {
    /// The hub, set once it is built; no login runs before that.
    hub: Arc<OnceLock<Hub>>,
}

impl SystemBrowsers {
    pub(crate) fn new(hub: Arc<OnceLock<Hub>>) -> Self {
        Self { hub }
    }
}

impl BrowserHost for SystemBrowsers {
    fn helper(&self) -> anyhow::Result<PathBuf> {
        let hub = self
            .hub
            .get()
            .ok_or_else(|| anyhow::anyhow!("the daemon is still starting"))?;
        crate::tracer_client::cached_tracer_exe(&hub.dirs)
    }

    fn find(&self) -> Option<Browser> {
        find_browser()
    }

    fn edge(&self) -> Option<Browser> {
        find_edge()
    }

    fn start(
        &self,
        browser: &Browser,
        folder: &ProfileFolder,
        address: &SignInAddress,
    ) -> std::io::Result<()> {
        start_browser(browser, folder, &address.0)
    }
}

/// The sign-ins' browser and the profiles kept for them.
pub(crate) struct SignIn {
    pub(crate) profiles: SignInProfiles,
    host: Box<dyn BrowserHost>,
}

impl SignIn {
    pub(crate) fn new(root: PathBuf, host: Box<dyn BrowserHost>) -> Self {
        Self {
            profiles: SignInProfiles::new(root),
            host,
        }
    }

    /// The start-up sweep of the profiles, before any client connects: those of
    /// accounts `service` no longer holds go too. Blocks.
    pub(crate) fn sweep(&self, service: &dyn AccountsService) {
        self.profiles.sweep(saved_accounts(service).as_ref());
    }

    /// Forget account `number`'s profile when `service` can be read and no
    /// longer holds the account. Blocks.
    pub(crate) fn forget_removed(&self, number: u32, service: &dyn AccountsService) {
        if saved_accounts(service).is_some_and(|saved| !saved.contains(&number)) {
            self.profiles.forget(number);
        }
    }
}

/// The numbers of the accounts `service` holds; `None`, with a warning, when
/// they cannot be read.
fn saved_accounts(service: &dyn AccountsService) -> Option<BTreeSet<u32>> {
    match service.snapshot() {
        Ok(snapshot) => Some(snapshot.accounts.iter().map(|row| row.number).collect()),
        Err(err) => {
            warn!(%err, "the saved accounts could not be read, so no account's sign-in profile is forgotten");
            None
        }
    }
}

/// What a look for the run's sign-in address came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    /// No address is there yet.
    Waiting,
    /// The address is handled: the browser started, or the run's end was
    /// claimed first and nothing did.
    Done,
    /// The address was refused or the browser did not start.
    Failed,
}

/// One login run's sign-in browser.
pub(crate) struct SignInRun {
    sign_in: Arc<SignIn>,
    browser: Browser,
    hosts: Vec<String>,
    file: PathBuf,
    account: Option<u32>,
    run: String,
    /// What the sign-in page opened in, once it did.
    opened: OnceLock<Opened>,
}

/// The browser a run started and the profile it started in.
struct Opened {
    profile: String,
    browser: String,
}

impl SignInRun {
    /// Point `cmd`'s login, for `account` in the scratch folder `scratch` of
    /// `run`, at the daemon's own browser start. `None`, with `cmd` as it was,
    /// when the CLI names no browser variable, this machine has no browser to
    /// start or the helper program is missing: the CLI then opens its page
    /// itself. Blocks.
    pub(crate) fn prepare(
        sign_in: &Arc<SignIn>,
        cmd: &mut LoginCommand,
        scratch: &Path,
        run: &str,
        account: Option<u32>,
    ) -> Option<Self> {
        let login = cmd.browser.clone()?;
        let Some(browser) = sign_in.host.find() else {
            info!(
                run,
                "no browser to keep a sign-in profile in; the login opens its page itself"
            );
            return None;
        };
        let helper = match sign_in.host.helper() {
            Ok(helper) => helper,
            Err(err) => {
                warn!(run, err = %format!("{err:#}"), "no program to hand the sign-in address over; the login opens its page itself");
                return None;
            }
        };
        let file = scratch.join(SIGN_IN_FILE);
        let (Some(helper), Some(file_text)) = (helper.to_str(), file.to_str()) else {
            warn!(
                run,
                "a sign-in path is not text; the login opens its page itself"
            );
            return None;
        };
        cmd.env.push((login.var, helper.to_owned()));
        cmd.env
            .push((SIGN_IN_FILE_VAR.to_owned(), file_text.to_owned()));
        Some(Self {
            sign_in: Arc::clone(sign_in),
            browser,
            hosts: login.hosts,
            file,
            account,
            run: run.to_owned(),
            opened: OnceLock::new(),
        })
    }

    /// Look for the run's sign-in address and, once it is there, start the
    /// browser on it while `running` says the run goes on. Called until it
    /// answers anything but [`Look::Waiting`], and never again. Blocks.
    pub(crate) fn look(&self, running: impl Fn() -> bool) -> Look {
        let raw = match read_address(&self.file) {
            Ok(raw) => raw,
            Err(err) if err.kind() == ErrorKind::NotFound => return Look::Waiting,
            Err(err) => {
                warn!(run = %self.run, %err, "the sign-in address could not be read");
                return Look::Failed;
            }
        };
        let address = match SignInAddress::check(&raw, &self.hosts) {
            Ok(address) => address,
            Err(why) => {
                warn!(run = %self.run, why, "the sign-in address is refused");
                return Look::Failed;
            }
        };
        match self.open(&address, running) {
            Ok(()) => Look::Done,
            Err(err) => {
                warn!(run = %self.run, browser = %self.browser.stem, %err, "the sign-in browser did not start");
                Look::Failed
            }
        }
    }

    /// Open `address` in the run's browser or, when that does not start (a
    /// packaged Firefox can refuse), once in Edge, in a profile of its own.
    fn open(&self, address: &SignInAddress, running: impl Fn() -> bool) -> std::io::Result<()> {
        let Err(err) = self.open_in(&self.browser, address, &running) else {
            return Ok(());
        };
        let edge = self.sign_in.host.edge();
        let Some(edge) = edge.filter(|edge| edge.stem != self.browser.stem) else {
            return Err(err);
        };
        warn!(run = %self.run, browser = %self.browser.stem, %err, "the sign-in browser did not start; Edge is tried instead");
        self.open_in(&edge, address, &running)
    }

    /// Start `browser` on `address` in the account's profile of that browser,
    /// unless the run's end is claimed by then. A new profile whose browser did
    /// not start is removed again.
    fn open_in(
        &self,
        browser: &Browser,
        address: &SignInAddress,
        running: &impl Fn() -> bool,
    ) -> std::io::Result<()> {
        let profiles = &self.sign_in.profiles;
        let folder = profiles.folder_for(self.account, &browser.stem, &self.run);
        profiles.make(&folder)?;
        if !running() {
            return Ok(());
        }
        if let Err(err) = self.sign_in.host.start(browser, &folder, address) {
            SignInProfiles::discard(&folder);
            return Err(err);
        }
        info!(
            run = %self.run,
            browser = %browser.stem,
            profile = %folder.id,
            fresh = folder.fresh,
            "the sign-in page opened in the account's own browser profile"
        );
        // One start per run, so the cell is still empty.
        let _ = self.opened.set(Opened {
            profile: folder.id,
            browser: browser.stem.clone(),
        });
        Ok(())
    }
}

/// At most one byte past [`MAX_ADDRESS_BYTES`] of the file at `path`, so a
/// longer address is seen as one.
fn read_address(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut raw = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_ADDRESS_BYTES as u64 + 1)
        .read_to_end(&mut raw)?;
    Ok(raw)
}

impl SignIn {
    /// Bring the map up to date with what a login's capture came to: the
    /// account it found keeps the profile the browser started in, when `run`
    /// started one, and the account asked for, `asked`, loses its profile when
    /// another account signed in there. An account `service` no longer holds,
    /// removed while its login ran, keeps no profile. Blocks.
    pub(crate) fn settle(
        &self,
        run: Option<&SignInRun>,
        asked: Option<u32>,
        captured: &Result<LoginCapture, AccountsFailure>,
        service: &dyn AccountsService,
    ) {
        match captured {
            Ok(capture) => {
                let Some(opened) = run.and_then(|run| run.opened.get()) else {
                    return;
                };
                self.profiles
                    .keep(capture.number, &opened.profile, &opened.browser);
                // Asked only after the entry is written: a removal drops the
                // entry after the account, so one of the two sees the other.
                self.forget_removed(capture.number, service);
            }
            Err(failure) if failure.code == OTHER_ACCOUNT => {
                if let Some(number) = asked {
                    self.profiles.forget(number);
                }
            }
            Err(_) => {}
        }
    }
}

#[cfg(all(test, windows))]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod real_browser;

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;

    fn hosts() -> Vec<String> {
        ["claude.ai", "claude.com", "anthropic.com"]
            .map(str::to_owned)
            .to_vec()
    }

    #[test]
    fn a_sign_in_address_on_a_listed_host_is_taken_as_it_is() {
        for address in [
            "https://claude.ai/oauth/authorize?code=true&state=a%20b&login_hint=me%40example.com",
            "https://claude.com/cai/oauth/authorize",
            "https://console.anthropic.com/oauth",
            "https://CLAUDE.AI/oauth",
            "https://claude.ai:443/oauth",
        ] {
            let taken = SignInAddress::check(address.as_bytes(), &hosts());
            assert_eq!(
                taken.as_ref().map(SignInAddress::as_str),
                Ok(address),
                "{address}"
            );
        }
        let longest = format!("https://claude.ai/{}", "a".repeat(MAX_ADDRESS_BYTES - 18));
        assert_eq!(longest.len(), MAX_ADDRESS_BYTES);
        assert!(SignInAddress::check(longest.as_bytes(), &hosts()).is_ok());
    }

    #[test]
    fn any_other_address_is_refused() {
        let too_long = format!("https://claude.ai/{}", "a".repeat(MAX_ADDRESS_BYTES - 17));
        for address in [
            "",
            "claude.ai/oauth",
            "http://claude.ai/oauth",
            "file:///C:/Windows",
            "javascript:alert(1)",
            "https://evilclaude.ai/oauth",
            "https://claude.ai.evil.com/oauth",
            "https://evil.com/claude.ai",
            "https://claude.ai@evil.com/oauth",
            "https://user@claude.ai/oauth",
            "https://user:word@claude.ai/oauth",
            "https://claude.ai:8443/oauth",
            "https://claude.ai./oauth",
            "https://claude.ai/a b",
            "https://claude.ai/a\tb",
            "https://claude.ai/oauth\n",
            "https://claude.ai/a\u{a0}b",
            "https://claude.ai/a\u{7}b",
            "https://claude.ai/\"--flag",
            "https://",
            &too_long,
        ] {
            assert!(
                SignInAddress::check(address.as_bytes(), &hosts()).is_err(),
                "{address:.60}"
            );
        }
        assert!(SignInAddress::check(b"https://claude.ai/\xff", &hosts()).is_err());
        assert!(SignInAddress::check(b"https://claude.ai/", &[]).is_err());
    }

    #[test]
    fn a_sign_in_address_never_shows_in_debug_output() {
        let address = SignInAddress::check(b"https://claude.ai/secret", &hosts())
            .expect("the address is taken");
        assert_eq!(format!("{address:?}"), "SignInAddress { .. }");
    }

    #[test]
    fn a_chromium_browser_starts_on_its_own_data_folder() {
        let dir = Path::new("profiles").join("run 1");
        for name in ["msedge.exe", "Chrome.exe", "brave.exe"] {
            let browser = Browser::at(PathBuf::from(name)).expect("the program has a name");
            let mut data_dir = OsString::from("--user-data-dir=");
            data_dir.push(&dir);
            assert_eq!(
                browser.arguments(&dir, "https://claude.ai/x"),
                [
                    data_dir,
                    "--no-first-run".into(),
                    "--no-default-browser-check".into(),
                    "--new-window".into(),
                    "https://claude.ai/x".into(),
                ],
                "{name}"
            );
        }
    }

    #[test]
    fn firefox_starts_on_its_own_profile() {
        let dir = Path::new("profiles").join("run 1");
        let browser = Browser::at(PathBuf::from("Firefox.exe")).expect("the program has a name");
        assert_eq!(browser.stem, "firefox");
        assert_eq!(
            browser.arguments(&dir, "https://claude.ai/x"),
            [
                OsString::from("-profile"),
                dir.into(),
                "-new-window".into(),
                "https://claude.ai/x".into(),
            ]
        );
    }

    #[test]
    fn windows_takes_a_known_default_browser_else_edge() {
        let edge_under = |dir: &str| {
            Path::new(dir)
                .join("Microsoft")
                .join("Edge")
                .join("Application")
                .join("msedge.exe")
        };
        let pick = |default: Option<&str>, installed: &[PathBuf]| {
            pick_on_windows(
                default.map(PathBuf::from),
                [Some("x86".into()), Some("x64".into())],
                |path| installed.iter().any(|program| program == path),
            )
            .map(|browser| browser.program)
        };
        let firefox = PathBuf::from("Firefox.exe");
        let opera = PathBuf::from("opera.exe");
        let (x86, x64) = (edge_under("x86"), edge_under("x64"));

        assert_eq!(
            pick(Some("Firefox.exe"), &[firefox.clone(), x86.clone()]),
            Some(firefox)
        );
        assert_eq!(
            pick(Some("opera.exe"), &[opera, x86.clone(), x64.clone()]),
            Some(x86.clone()),
            "an unknown default gives Edge"
        );
        assert_eq!(
            pick(Some("Firefox.exe"), std::slice::from_ref(&x64)),
            Some(x64),
            "a default that is gone gives Edge"
        );
        assert_eq!(pick(None, std::slice::from_ref(&x86)), Some(x86));
        assert_eq!(pick(None, &[]), None);
    }
}
