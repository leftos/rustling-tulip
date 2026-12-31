//! The browser profiles kept for the saved accounts' sign-ins: one folder per
//! profile under `<data dir>/sign-in-browsers`, and `profiles.json` beside
//! them, which maps an account number to its profile's id and the browser that
//! made it.
//!
//! Every read, change and write of the map goes through one mutex. A folder no
//! entry names is a leftover (a login that was not saved, a mapping replaced or
//! forgotten), and the start-up sweep removes it.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing::{info, warn};

/// The map's file, in the profiles' root.
const MAP_FILE: &str = "profiles.json";

/// The map's shape this daemon reads and writes.
const SCHEMA_VERSION: u32 = 1;

/// What a folder the sweep removes is renamed to, before its id.
const TRASH_PREFIX: &str = ".trash-";

/// The entry a running Chromium browser keeps in its profile off Windows.
const CHROMIUM_LOCK: &str = "SingletonLock";

/// The file a running Firefox holds an `fcntl` lock on in its profile off
/// Windows; the file itself stays when Firefox exits.
const FIREFOX_LOCK: &str = ".parentlock";

/// An account's profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    /// The profile's folder name: the id of the run that made it.
    id: String,
    /// The lower-case stem of the browser's executable.
    browser: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MapFile {
    schema_version: u32,
    profiles: BTreeMap<u32, Entry>,
}

/// Why the map could not be read.
#[derive(Debug, thiserror::Error)]
enum LoadError {
    #[error("the file could not be read: {0}")]
    Read(std::io::Error),
    #[error("the file is not a profile map: {0}")]
    Shape(serde_json::Error),
    #[error("the file has the unknown schemaVersion {0}")]
    Version(u32),
}

/// The profile folder a sign-in's browser runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProfileFolder {
    pub(crate) id: String,
    pub(crate) path: PathBuf,
    /// Whether the folder is a new profile, not made yet.
    pub(crate) fresh: bool,
}

/// The profiles under one root.
pub(crate) struct SignInProfiles {
    root: PathBuf,
    /// Held across every read, change and write of the map.
    map: Mutex<()>,
}

impl SignInProfiles {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            map: Mutex::new(()),
        }
    }

    /// The folder for `run`'s sign-in with `browser`: the one kept for
    /// `account` when that browser made it and it still exists, else a new one
    /// named by the run. Makes nothing.
    pub(crate) fn folder_for(
        &self,
        account: Option<u32>,
        browser: &str,
        run: &str,
    ) -> ProfileFolder {
        let kept = account
            .and_then(|number| {
                let _held = crate::sync::lock(&self.map);
                self.load_or_none().remove(&number)
            })
            .filter(|entry| entry.browser == browser && is_plain_id(&entry.id))
            .map(|entry| (self.root.join(&entry.id), entry.id))
            .filter(|(path, _)| is_real_dir(path));
        match kept {
            Some((path, id)) => ProfileFolder {
                id,
                path,
                fresh: false,
            },
            None => ProfileFolder {
                id: run.to_owned(),
                path: self.root.join(run),
                fresh: true,
            },
        }
    }

    /// Make `folder`, and the root, when it is a new profile: owner-only off
    /// Windows, where both inherit the data dir's DACL.
    pub(crate) fn make(&self, folder: &ProfileFolder) -> std::io::Result<()> {
        if !folder.fresh {
            return Ok(());
        }
        self.make_root()?;
        owner_only_builder().create(&folder.path)
    }

    /// Remove `folder` when it is a new profile, whose browser did not start. A
    /// failure is logged; the start-up sweep then removes it.
    pub(crate) fn discard(folder: &ProfileFolder) {
        if folder.fresh
            && let Err(err) = std::fs::remove_dir_all(&folder.path)
        {
            warn!(%err, profile = %folder.id, "a sign-in profile whose browser did not start could not be removed");
        }
    }

    fn make_root(&self) -> std::io::Result<()> {
        owner_only_builder().recursive(true).create(&self.root)
    }

    /// Record `folder` as account `number`'s profile, made by `browser`. A
    /// failure is logged, and the account's next sign-in starts with a new
    /// profile.
    pub(crate) fn keep(&self, number: u32, folder: &str, browser: &str) {
        let entry = Entry {
            id: folder.to_owned(),
            browser: browser.to_owned(),
        };
        self.change("keep", number, |profiles| {
            profiles.insert(number, entry);
        });
    }

    /// Drop account `number`'s entry; its folder goes at the next start's
    /// sweep, since its browser may still be open. A failure is logged.
    pub(crate) fn forget(&self, number: u32) {
        self.change("forget", number, |profiles| {
            profiles.remove(&number);
        });
    }

    /// Read the map, apply `change` and write it when that changed it. A map
    /// that is no map is replaced; one that cannot be read is left alone, since
    /// it may hold every other account's entry.
    fn change(
        &self,
        what: &'static str,
        account: u32,
        change: impl FnOnce(&mut BTreeMap<u32, Entry>),
    ) {
        let _held = crate::sync::lock(&self.map);
        let mut profiles = match self.load() {
            Ok(profiles) => profiles,
            Err(err @ LoadError::Read(_)) => {
                warn!(%err, what, account, "the sign-in profile map was not changed");
                return;
            }
            Err(err) => {
                warn!(%err, "the sign-in profile map is replaced");
                BTreeMap::new()
            }
        };
        let before = profiles.clone();
        change(&mut profiles);
        if profiles == before {
            return;
        }
        if let Err(err) = self.save(profiles) {
            warn!(err = %format!("{err:#}"), what, account, "the sign-in profile map could not be written");
        }
    }

    fn save(&self, profiles: BTreeMap<u32, Entry>) -> anyhow::Result<()> {
        self.make_root()?;
        let bytes = serde_json::to_vec_pretty(&MapFile {
            schema_version: SCHEMA_VERSION,
            profiles,
        })?;
        crate::atomic_file::write_atomic(&self.root.join(MAP_FILE), &bytes)
    }

    /// The map as the file holds it; none when there is no file.
    fn load(&self) -> Result<BTreeMap<u32, Entry>, LoadError> {
        let bytes = match std::fs::read(self.root.join(MAP_FILE)) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(err) => return Err(LoadError::Read(err)),
        };
        let file: MapFile = serde_json::from_slice(&bytes).map_err(LoadError::Shape)?;
        if file.schema_version != SCHEMA_VERSION {
            return Err(LoadError::Version(file.schema_version));
        }
        Ok(file.profiles)
    }

    /// The map, or no entries, with a warning, when it cannot be read.
    fn load_or_none(&self) -> BTreeMap<u32, Entry> {
        self.load().unwrap_or_else(|err| {
            warn!(%err, "the sign-in profile map reads as no profiles");
            BTreeMap::new()
        })
    }

    /// The start-up sweep, before any client connects: drop the entries of
    /// accounts not among `saved`, unless that is not known (`None`), then
    /// remove each folder no entry names. A map that exists but cannot be read
    /// changes nothing.
    pub(crate) fn sweep(&self, saved: Option<&BTreeSet<u32>>) {
        let _held = crate::sync::lock(&self.map);
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => return,
            Err(err) => {
                warn!(%err, "could not read the sign-in profiles' folder");
                return;
            }
        };
        let profiles = match self.load() {
            Ok(profiles) => profiles,
            Err(err) => {
                warn!(%err, "the sign-in profile map cannot be read, so no profile folder is removed");
                return;
            }
        };
        let profiles = self.drop_removed(profiles, saved);
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name();
            let named = profiles
                .values()
                .any(|kept| name.eq_ignore_ascii_case(&kept.id));
            // The entry's own type: a link is no folder here.
            let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_dir && !named {
                remove_leftover(&self.root, &entry.path(), &name.to_string_lossy());
            }
        }
    }

    /// `profiles` without the entries of accounts not among `saved`, as the
    /// file then holds them; all of them when `saved` is not known or the file
    /// cannot be written. The caller holds the map's mutex.
    fn drop_removed(
        &self,
        profiles: BTreeMap<u32, Entry>,
        saved: Option<&BTreeSet<u32>>,
    ) -> BTreeMap<u32, Entry> {
        let Some(saved) = saved else {
            return profiles;
        };
        let mut left = profiles.clone();
        left.retain(|number, _| saved.contains(number));
        if left == profiles {
            return profiles;
        }
        match self.save(left.clone()) {
            Ok(()) => left,
            Err(err) => {
                warn!(err = %format!("{err:#}"), "the sign-in profile map could not be written; the removed accounts' profiles stay");
                profiles
            }
        }
    }
}

/// Remove the leftover profile folder at `path`, named `name`, under `root`:
/// renamed first, which fails on Windows while its browser still runs, so a
/// profile in use stays whole for a later start.
fn remove_leftover(root: &Path, path: &Path, name: &str) {
    let trash = if name.starts_with(TRASH_PREFIX) {
        path.to_owned()
    } else {
        if cfg!(unix) && holds_browser_lock(path) {
            info!(profile = %name, "a leftover sign-in profile is in use; it is left for a later start");
            return;
        }
        let trash = root.join(format!("{TRASH_PREFIX}{name}"));
        if let Err(err) = std::fs::rename(path, &trash) {
            info!(%err, profile = %name, "a leftover sign-in profile is left for a later start");
            return;
        }
        trash
    };
    match std::fs::remove_dir_all(&trash) {
        Ok(()) => info!(profile = %name, "a leftover sign-in profile was removed"),
        Err(err) => {
            warn!(%err, profile = %name, "a leftover sign-in profile could not be removed whole");
        }
    }
}

/// Whether a browser runs on the profile at `dir`, asked off Windows, where a
/// folder in use can still be renamed: Chromium's lock entry is there, a
/// dangling link included, or another process holds Firefox's lock.
fn holds_browser_lock(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join(CHROMIUM_LOCK)).is_ok()
        || is_locked_elsewhere(&dir.join(FIREFOX_LOCK))
}

/// Whether another process holds an `fcntl` lock on the file at `path`. One
/// that cannot be asked about counts as held; a missing one does not.
#[cfg(unix)]
fn is_locked_elsewhere(path: &Path) -> bool {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return false,
        Err(err) => {
            warn!(%err, "a sign-in profile's lock file could not be opened; the profile counts as in use");
            return true;
        }
    };
    // The write lock on the whole file, from its start (`SEEK_SET`, 0), that
    // would clash with any held one.
    let mut lock = libc::flock {
        l_start: 0,
        l_len: 0,
        l_pid: 0,
        l_type: libc::F_WRLCK as _,
        l_whence: 0,
    };
    // SAFETY: the descriptor is `file`'s, open here, and `lock` is a whole
    // `flock` the call may write, which outlives it.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &raw mut lock) } == -1 {
        let err = std::io::Error::last_os_error();
        warn!(%err, "a sign-in profile's lock could not be read; the profile counts as in use");
        return true;
    }
    i32::from(lock.l_type) != i32::from(libc::F_UNLCK)
}

/// Windows refuses the rename of a folder in use, so no lock is asked about.
#[cfg(not(unix))]
fn is_locked_elsewhere(_path: &Path) -> bool {
    false
}

/// Whether `path` is a folder itself, not a link to one.
fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Whether `id` can only name an entry of the profiles' root: letters, digits
/// and dashes, as a run's id has, so no separator, drive, dot or device path.
fn is_plain_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// A folder builder that makes owner-only folders off Windows.
fn owner_only_builder() -> std::fs::DirBuilder {
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt as _;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;
    use crate::server::test_support::ScratchDir;

    fn profiles(scratch: &ScratchDir) -> SignInProfiles {
        SignInProfiles::new(scratch.path().join("sign-in-browsers"))
    }

    /// Write `text` as the map.
    fn write_map(profiles: &SignInProfiles, text: &str) {
        std::fs::create_dir_all(&profiles.root).expect("the root can be made");
        std::fs::write(profiles.root.join(MAP_FILE), text).expect("the map can be written");
    }

    fn make_folder(profiles: &SignInProfiles, name: &str) -> PathBuf {
        let path = profiles.root.join(name);
        std::fs::create_dir_all(&path).expect("the profile folder can be made");
        std::fs::write(path.join("cookies"), "x").expect("the profile takes a file");
        path
    }

    #[test]
    fn a_kept_profile_is_found_again_by_its_browser_only() {
        let scratch = ScratchDir::new("sign-in-round-trip");
        let first = profiles(&scratch);
        let folder = first.folder_for(Some(3), "firefox", "run-1");
        assert_eq!((folder.id.as_str(), folder.fresh), ("run-1", true));
        assert!(!folder.path.exists(), "choosing a folder makes nothing");
        first.make(&folder).expect("the folder is made");
        first.keep(3, &folder.id, "firefox");

        let text = std::fs::read_to_string(first.root.join(MAP_FILE)).expect("the map was written");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).expect("the map is JSON"),
            serde_json::json!({
                "schemaVersion": 1,
                "profiles": {"3": {"id": "run-1", "browser": "firefox"}}
            })
        );
        let again = profiles(&scratch);
        let ids = |account, browser| {
            let folder = again.folder_for(account, browser, "run-2");
            (folder.id, folder.fresh)
        };
        assert_eq!(ids(Some(3), "firefox"), ("run-1".to_owned(), false));
        assert_eq!(ids(Some(3), "msedge"), ("run-2".to_owned(), true));
        assert_eq!(ids(Some(4), "firefox"), ("run-2".to_owned(), true));
        assert_eq!(ids(None, "firefox"), ("run-2".to_owned(), true));

        again.forget(3);
        assert_eq!(ids(Some(3), "firefox"), ("run-2".to_owned(), true));
    }

    #[test]
    fn a_kept_profile_whose_folder_is_gone_starts_anew() {
        let scratch = ScratchDir::new("sign-in-folder-gone");
        let profiles = profiles(&scratch);
        profiles.keep(3, "run-1", "firefox");

        let folder = profiles.folder_for(Some(3), "firefox", "run-2");

        assert_eq!((folder.id.as_str(), folder.fresh), ("run-2", true));
    }

    #[test]
    fn a_map_that_is_none_reads_as_no_profiles_and_is_replaced() {
        for (tag, text) in [
            ("corrupt", "{\"schemaVersion\":1,"),
            (
                "version",
                r#"{"schemaVersion":2,"profiles":{"3":{"id":"run-1","browser":"firefox"}}}"#,
            ),
        ] {
            let scratch = ScratchDir::new(&format!("sign-in-map-{tag}"));
            let profiles = profiles(&scratch);
            write_map(&profiles, text);
            make_folder(&profiles, "run-1");

            let folder = profiles.folder_for(Some(3), "firefox", "run-2");
            assert!(folder.fresh, "{tag}");

            profiles.keep(3, "run-1", "firefox");
            let folder = profiles.folder_for(Some(3), "firefox", "run-2");
            assert_eq!(folder.id, "run-1", "{tag}");
        }
    }

    #[test]
    fn a_hostile_id_is_never_used() {
        let scratch = ScratchDir::new("sign-in-hostile-id");
        let profiles = profiles(&scratch);
        std::fs::create_dir_all(scratch.path().join("x")).expect("the outside folder is made");
        std::fs::create_dir_all(profiles.root.join("a").join("b"))
            .expect("the inner folder is made");
        for id in [
            "..\\x", "../x", "C:\\x", "C:x", "a/b", "a\\b", "..", ".", "", "/x",
        ] {
            let map = serde_json::json!({
                "schemaVersion": 1,
                "profiles": {"3": {"id": id, "browser": "firefox"}}
            });
            write_map(&profiles, &map.to_string());

            let folder = profiles.folder_for(Some(3), "firefox", "run-2");

            assert_eq!(
                (folder.id.as_str(), folder.fresh),
                ("run-2", true),
                "{id:?}"
            );
        }
    }

    #[test]
    fn the_sweep_removes_only_the_folders_no_entry_names() {
        let scratch = ScratchDir::new("sign-in-sweep");
        let profiles = profiles(&scratch);
        let named = make_folder(&profiles, "run-1");
        let unnamed = make_folder(&profiles, "run-2");
        let trash = make_folder(&profiles, ".trash-run-0");
        profiles.keep(3, "run-1", "firefox");

        profiles.sweep(None);

        assert!(named.join("cookies").exists(), "a named folder is kept");
        assert!(!unnamed.exists(), "an unnamed folder is removed");
        assert!(!trash.exists(), "an earlier sweep's leftover is removed");
        assert!(!profiles.root.join(".trash-run-2").exists());
        assert!(profiles.root.join(MAP_FILE).exists());
    }

    #[test]
    fn the_sweep_drops_the_profiles_of_accounts_no_longer_saved() {
        let scratch = ScratchDir::new("sign-in-sweep-removed");
        let profiles = profiles(&scratch);
        let saved = make_folder(&profiles, "run-1");
        let removed = make_folder(&profiles, "run-2");
        profiles.keep(3, "run-1", "firefox");
        profiles.keep(4, "run-2", "firefox");

        profiles.sweep(None);
        assert!(removed.exists(), "an unreadable store changes nothing");

        profiles.sweep(Some(&BTreeSet::from([3])));

        assert!(saved.join("cookies").exists());
        assert!(!removed.exists(), "the removed account's folder is removed");
        let numbers: Vec<u32> = profiles
            .load()
            .expect("the map reads")
            .into_keys()
            .collect();
        assert_eq!(numbers, [3]);
    }

    #[test]
    fn the_sweep_without_a_map_removes_every_folder() {
        let scratch = ScratchDir::new("sign-in-sweep-no-map");
        let profiles = profiles(&scratch);
        profiles.sweep(None);
        assert!(!profiles.root.exists(), "a sweep makes nothing");
        let unnamed = make_folder(&profiles, "run-2");

        profiles.sweep(None);

        assert!(!unnamed.exists());
    }

    #[test]
    fn the_sweep_removes_nothing_when_the_map_cannot_be_read() {
        let scratch = ScratchDir::new("sign-in-sweep-unreadable");
        let profiles = profiles(&scratch);
        let folder = make_folder(&profiles, "run-2");
        write_map(&profiles, "not json");

        profiles.sweep(None);

        assert!(folder.join("cookies").exists());
    }

    /// A running browser holds files in its profile open.
    #[cfg(windows)]
    #[test]
    fn the_sweep_leaves_a_folder_in_use_whole() {
        let scratch = ScratchDir::new("sign-in-sweep-in-use");
        let profiles = profiles(&scratch);
        let folder = make_folder(&profiles, "run-2");
        let held = std::fs::File::open(folder.join("cookies")).expect("the file opens");

        profiles.sweep(None);

        assert!(folder.join("cookies").exists(), "a folder in use is left");
        drop(held);
        profiles.sweep(None);
        assert!(!folder.exists(), "the next sweep removes it");
    }

    #[test]
    fn a_browsers_lock_entry_is_seen() {
        let scratch = ScratchDir::new("sign-in-lock-entry");
        assert!(!holds_browser_lock(scratch.path()));
        std::fs::write(scratch.path().join("SingletonLock"), "").expect("the entry is made");
        assert!(holds_browser_lock(scratch.path()));
    }

    /// Names the lock file [`holds_the_lock_it_is_given`] locks.
    #[cfg(unix)]
    const LOCK_FILE_VAR: &str = "RUSTLING_TULIP_TEST_HOLD_LOCK";

    /// No test by itself: run as a child process with [`LOCK_FILE_VAR`] set,
    /// it locks that file as Firefox locks its profile's, says so on its output
    /// and holds the lock until its input ends.
    #[cfg(unix)]
    #[test]
    fn holds_the_lock_it_is_given() {
        use std::io::{Read as _, Write as _};
        use std::os::fd::AsRawFd as _;

        let Some(path) = std::env::var_os(LOCK_FILE_VAR) else {
            return;
        };
        let file = std::fs::File::create(path).expect("the lock file is made");
        let lock = libc::flock {
            l_start: 0,
            l_len: 0,
            l_pid: 0,
            l_type: libc::F_WRLCK as _,
            l_whence: 0,
        };
        // SAFETY: the descriptor is `file`'s, open here, and `lock` is a whole
        // `flock` that outlives the call.
        let taken = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &raw const lock) };
        assert_eq!(taken, 0, "{}", std::io::Error::last_os_error());
        std::io::stdout()
            .write_all(b"\nheld\n")
            .expect("the parent is told");
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    }

    /// Firefox's lock file stays after it exits; only the lock on it says that
    /// it runs.
    #[cfg(unix)]
    #[test]
    fn the_sweep_leaves_a_profile_whose_firefox_runs() {
        use std::io::{BufRead as _, BufReader};
        use std::process::{Command, Stdio};

        let scratch = ScratchDir::new("sign-in-sweep-firefox");
        let profiles = profiles(&scratch);
        let folder = make_folder(&profiles, "run-2");
        let this_test = std::env::current_exe().expect("the test program has a path");
        let mut holder = Command::new(this_test)
            .args([
                "accounts::sign_in_profiles::tests::holds_the_lock_it_is_given",
                "--exact",
                "--nocapture",
            ])
            .env(LOCK_FILE_VAR, folder.join(".parentlock"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the holder starts");
        let output = holder.stdout.take().expect("the holder's output is piped");
        let mut lines = BufReader::new(output).lines().map_while(Result::ok);
        assert!(lines.any(|line| line == "held"), "the lock is held");

        profiles.sweep(None);
        let left = folder.join("cookies").exists();

        drop(holder.stdin.take());
        lines.for_each(drop);
        holder.wait().expect("the holder ends");
        assert!(left, "a profile in use is left");
        assert!(folder.join(".parentlock").exists(), "the file stays");

        profiles.sweep(None);
        assert!(!folder.exists(), "the next sweep removes it");
    }

    /// The sweep never follows a link out of the root.
    #[cfg(unix)]
    #[test]
    fn the_sweep_leaves_a_link_and_what_it_names() {
        let scratch = ScratchDir::new("sign-in-sweep-link");
        let profiles = profiles(&scratch);
        let outside = scratch.path().join("outside");
        std::fs::create_dir_all(&outside).expect("the outside folder is made");
        std::fs::create_dir_all(&profiles.root).expect("the root is made");
        std::os::unix::fs::symlink(&outside, profiles.root.join("run-2"))
            .expect("the link is made");

        profiles.sweep(None);

        assert!(outside.exists());
    }
}
