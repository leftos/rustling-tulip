//! The phone app's share extension, as plain Rust: how a shared file, text
//! or link lands in the app's share inbox (`apps/native/src/phone/inbox.rs`
//! reads it). The iOS binary (`src/main.rs`) wraps it in the extension
//! class.
//!
//! Each item is a manifest `{id}.json` and, for a file, its payload
//! `{id}.bin`. The payload is written first, then the manifest lands by
//! renaming `{id}.json.tmp`, so the app never reads a manifest whose payload
//! is still being written. Nothing a shared item says names a path: a file's
//! name goes only into the manifest's `name`, made one plain file name.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// The App Group the phone app and its share extension share.
pub const GROUP_ID: &str = "group.dev.leftos.rustling-tulip.phone";

/// The inbox folder inside the App Group container.
pub const GROUP_FOLDER: &str = "ShareInbox";

/// The largest file the extension writes: 64 MiB; a larger one is skipped.
pub const FILE_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The most a manifest may hold: 1 MiB, the most the app reads.
pub const MANIFEST_MAX_BYTES: usize = 1024 * 1024;

/// The manifest version the app reads.
const MANIFEST_VERSION: u32 = 1;

/// The type a shared link conforms to.
pub const URL_TYPE: &str = "public.url";

/// The type a shared file's location conforms to.
pub const FILE_URL_TYPE: &str = "public.file-url";

/// The type plain text conforms to.
pub const TEXT_TYPE: &str = "public.plain-text";

/// The types that make a provider a link or text rather than a file:
/// these, and the `public.utf8` and `public.utf16` text variants.
const TEXT_OR_URL_TYPES: [&str; 3] = [URL_TYPE, TEXT_TYPE, "public.text"];

/// The URL the extension asks iOS to open once it has written a shared
/// item, which brings the app to the front; its scheme is the one
/// apps/ios/Info.plist registers.
pub const OPEN_APP_URL: &str = "rustling-tulip://share";

/// How long the extension waits for its providers before it completes the
/// request anyway: 30 s.
pub const DEADLINE_SECS: u64 = 30;

/// What a provider's item is written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    /// A file, copied from the provider's file representation.
    File,
    /// A link.
    Url,
    /// Plain text.
    Text,
}

/// A shared file's name when its own is empty or not a name at all.
const FALLBACK_NAME: &str = "shared";

/// What a shared item is, as the manifest's `kind` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A file: its bytes are the payload.
    File,
    /// Plain text, held in the manifest.
    Text,
    /// A link, held in the manifest.
    Url,
}

/// A text item's kind: plain text or a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKind {
    /// Plain text.
    Text,
    /// A link.
    Url,
}

/// One shared item, as its manifest describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item<'a> {
    /// A file named `name`, already one plain file name.
    File {
        /// The file's name.
        name: &'a str,
    },
    /// Plain text.
    Text(&'a str),
    /// A link.
    Url(&'a str),
}

/// Why an item was not written.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    /// The file is over [`FILE_MAX_BYTES`]; it holds this many bytes.
    #[error("the file is {0} bytes, over the {FILE_MAX_BYTES}-byte cap")]
    TooLarge(u64),
    /// The manifest would be over [`MANIFEST_MAX_BYTES`]; it would hold
    /// this many bytes.
    #[error("the manifest is {0} bytes, over the {MANIFEST_MAX_BYTES}-byte cap")]
    ManifestTooLarge(usize),
    /// A file could not be read or written.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The manifest could not be serialized.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The payload was removed or replaced while the item was written,
    /// most likely by a later share clearing the inbox; nothing is left.
    #[error("the payload was removed while the item was written")]
    Replaced,
}

/// What [`Inbox::land_file`] and [`Inbox::land_text`] did: the clear of an
/// earlier share they ran (`Ok(None)` when they ran none, as a pre-check
/// failed or an earlier item of this share's already cleared), and the
/// item's id or why it was not written.
#[derive(Debug)]
pub struct Landing {
    /// The clear's outcome: how many manifests it removed, or its error.
    pub cleared: io::Result<Option<usize>>,
    /// The item's id, or why it was not written.
    pub written: Result<String, WriteError>,
}

/// One manifest as the app reads it.
#[derive(Serialize)]
struct Manifest<'a> {
    v: u32,
    id: &'a str,
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    created: i64,
}

/// What a provider registering `types` is written as: a file when it has
/// a file URL or any type that is not a link or text type; else a link
/// when it has `public.url`; else text when it has `public.plain-text`;
/// else nothing.
#[must_use]
pub fn classify(types: &[&str]) -> Option<ItemKind> {
    if types
        .iter()
        .any(|kind| *kind == FILE_URL_TYPE || !is_text_or_url(kind))
    {
        Some(ItemKind::File)
    } else if types.contains(&URL_TYPE) {
        Some(ItemKind::Url)
    } else if types.contains(&TEXT_TYPE) {
        Some(ItemKind::Text)
    } else {
        None
    }
}

/// The type a file provider's file is loaded as: its first registered type
/// that is neither a file URL nor a link or text type; `None` when it has
/// only those, so its file URL is loaded instead.
#[must_use]
pub fn file_type<'a>(types: &[&'a str]) -> Option<&'a str> {
    types
        .iter()
        .copied()
        .find(|kind| *kind != FILE_URL_TYPE && !is_text_or_url(kind))
}

/// Whether `kind` is one of the link or text types.
fn is_text_or_url(kind: &str) -> bool {
    TEXT_OR_URL_TYPES.contains(&kind)
        || kind.starts_with("public.utf8")
        || kind.starts_with("public.utf16")
}

/// A write admitted into the request by [`Request::admit`], to be handed
/// back to [`Request::finish`] once it is done.
#[derive(Debug)]
pub struct Admitted(());

/// The request is complete: the caller completes it now, asking iOS to
/// open the app first when `open_app`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    /// Whether at least one item landed in the inbox.
    pub open_app: bool,
}

/// The counts behind a [`Request`].
#[derive(Debug)]
struct RequestState {
    left: usize,
    closed: bool,
    in_flight: usize,
    landed: bool,
    completed: bool,
}

impl RequestState {
    /// The completion, once only: when the request is closed and no
    /// admitted write is still running.
    fn settle(&mut self) -> Option<Completion> {
        if self.closed && self.in_flight == 0 {
            self.complete()
        } else {
            None
        }
    }

    /// The completion now, unless the request already completed.
    fn complete(&mut self) -> Option<Completion> {
        if self.completed {
            return None;
        }
        self.completed = true;
        Some(Completion {
            open_app: self.landed,
        })
    }

    /// One provider has answered; the last closes the request.
    fn answered(&mut self) {
        self.left = self.left.saturating_sub(1);
        if self.left == 0 {
            self.closed = true;
        }
    }
}

/// The share request: the providers still to answer, the writes still
/// running and whether any item landed. It closes when the last provider
/// answers or the deadline passes, after which no answer is admitted, and
/// completes exactly once: when it is closed and every admitted write has
/// finished, or at the backstop whatever is still running.
#[derive(Debug)]
pub struct Request(Mutex<RequestState>);

impl Request {
    /// A request over `providers` answers.
    #[must_use]
    pub fn new(providers: usize) -> Self {
        Self(Mutex::new(RequestState {
            left: providers,
            closed: false,
            in_flight: 0,
            landed: false,
            completed: false,
        }))
    }

    /// Admits an answer's write; `None` once the request is closed, so the
    /// answer writes nothing.
    pub fn admit(&self) -> Option<Admitted> {
        let mut state = self.state();
        if state.closed {
            return None;
        }
        state.in_flight += 1;
        Some(Admitted(()))
    }

    /// An admitted write is done, its item `landed` in the inbox or not;
    /// its provider has answered. The completion when this closes the
    /// request and no other write is running.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "taking the token by value lets each admitted write finish once"
    )]
    pub fn finish(&self, admitted: Admitted, landed: bool) -> Option<Completion> {
        let Admitted(()) = admitted;
        let mut state = self.state();
        state.in_flight = state.in_flight.saturating_sub(1);
        state.landed |= landed;
        state.answered();
        state.settle()
    }

    /// A provider answered with nothing to write; the completion as for
    /// [`Request::finish`].
    pub fn answer_without_write(&self) -> Option<Completion> {
        let mut state = self.state();
        state.answered();
        state.settle()
    }

    /// The deadline passed (or there is nothing to wait for): no later
    /// answer is admitted, and the completion when no write is running.
    pub fn expire(&self) -> Option<Completion> {
        let mut state = self.state();
        state.closed = true;
        state.settle()
    }

    /// The backstop passed: the completion now, whatever is still running,
    /// unless the request already completed.
    pub fn backstop(&self) -> Option<Completion> {
        let mut state = self.state();
        state.closed = true;
        state.complete()
    }

    /// The state, recovered from a poisoned lock as its counts stay whole.
    fn state(&self) -> std::sync::MutexGuard<'_, RequestState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Clears an earlier share from the inbox once: the first item this share
/// writes, once it has passed its checks ([`Inbox::land_file`],
/// [`Inbox::land_text`]), clears it, and every later item leaves the inbox
/// alone.
#[derive(Debug, Default)]
pub struct ClearOnce(Mutex<bool>);

impl ClearOnce {
    /// Clears `inbox` of every item an earlier share left, the first time it
    /// is asked only, and gives how many manifests that removed; `None` on
    /// every later call, so this share's own items are never cleared.
    ///
    /// Every write asks before it writes, and the lock is held across the
    /// first clear, so a later item of this share's never lands inside it.
    /// The clear removes every file in the inbox, an earlier share's writes
    /// still in flight included, so it runs before this share writes any.
    ///
    /// # Errors
    ///
    /// The inbox's clear error, which the caller logs before it writes its
    /// item anyway.
    pub fn clear(&self, inbox: &Inbox) -> io::Result<Option<usize>> {
        let mut cleared = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if *cleared {
            return Ok(None);
        }
        *cleared = true;
        inbox.clear().map(Some)
    }
}

/// Whether a file of `len` bytes is written: at most [`FILE_MAX_BYTES`].
#[must_use]
pub fn fits(len: u64) -> bool {
    len <= FILE_MAX_BYTES
}
/// A fresh item id: a random UUID as 32 lowercase hex digits, one plain
/// file name.
#[must_use]
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// The time now in milliseconds since the Unix epoch, as a manifest's
/// `created` holds it; 0 for a clock before the epoch.
#[must_use]
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

/// `name` as one plain file name the app accepts: each `/`, `\\`, `:` and
/// NUL becomes `_`, and an empty name, `.` or `..` becomes `shared`.
#[must_use]
pub fn plain_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if matches!(ch, '/' | '\\' | ':' | '\0') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        FALLBACK_NAME.to_owned()
    } else {
        cleaned
    }
}

/// The manifest bytes for `item` with id `id`, shared at `created`
/// milliseconds: a file names its payload `{id}.bin` and holds no text; text
/// and a link hold their text and name no payload.
///
/// # Errors
///
/// Fails when the manifest would be over [`MANIFEST_MAX_BYTES`].
pub fn manifest_json(id: &str, item: Item<'_>, created: i64) -> Result<Vec<u8>, WriteError> {
    let (kind, name, text) = match item {
        Item::File { name } => (Kind::File, Some(name), None),
        Item::Text(text) => (Kind::Text, None, Some(text)),
        Item::Url(text) => (Kind::Url, None, Some(text)),
    };
    let manifest = Manifest {
        v: MANIFEST_VERSION,
        id,
        kind,
        name,
        payload: (kind == Kind::File).then(|| format!("{id}.bin")),
        text,
        created,
    };
    let bytes = serde_json::to_vec(&manifest)?;
    if bytes.len() > MANIFEST_MAX_BYTES {
        return Err(WriteError::ManifestTooLarge(bytes.len()));
    }
    Ok(bytes)
}

/// The share inbox folder items are written into.
#[derive(Clone, Debug)]
pub struct Inbox {
    dir: PathBuf,
}

impl Inbox {
    /// The inbox at `dir`, made when the first item is written.
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The inbox folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Writes a text or link item holding `text`, shared at `created`
    /// milliseconds, and returns its id.
    ///
    /// # Errors
    ///
    /// Fails when the manifest would be over [`MANIFEST_MAX_BYTES`] or
    /// cannot be written; nothing is left behind.
    pub fn write_text(
        &self,
        kind: TextKind,
        text: &str,
        created: i64,
    ) -> Result<String, WriteError> {
        let (id, json) = text_manifest(kind, text, created)?;
        self.place_text(id, &json)
    }

    /// Like [`Inbox::write_text`], but first clears an earlier share through
    /// `clear`, and only once the manifest has been built within
    /// [`MANIFEST_MAX_BYTES`]: an item that fails that check clears nothing.
    pub fn land_text(
        &self,
        clear: &ClearOnce,
        kind: TextKind,
        text: &str,
        created: i64,
    ) -> Landing {
        match text_manifest(kind, text, created) {
            Ok((id, json)) => {
                let cleared = clear.clear(self);
                Landing {
                    cleared,
                    written: self.place_text(id, &json),
                }
            }
            Err(err) => Landing {
                cleared: Ok(None),
                written: Err(err),
            },
        }
    }

    /// Lands a text item's manifest `json` as `{id}.json` and returns `id`.
    fn place_text(&self, id: String, json: &[u8]) -> Result<String, WriteError> {
        fs::create_dir_all(&self.dir)?;
        self.place_manifest(&id, json)?;
        Ok(id)
    }

    /// Writes the file at `source`, shared as `name` at `created`
    /// milliseconds, and returns its id: its bytes are copied into the
    /// payload, then the manifest lands.
    ///
    /// # Errors
    ///
    /// Fails with [`WriteError::TooLarge`] for a file over
    /// [`FILE_MAX_BYTES`], which writes nothing, and when the file cannot be
    /// read or the item written; nothing is left behind.
    pub fn write_file(
        &self,
        source: &Path,
        name: &str,
        created: i64,
    ) -> Result<String, WriteError> {
        let len = fs::metadata(source)?.len();
        if !fits(len) {
            return Err(WriteError::TooLarge(len));
        }
        self.write_with(name, created, |payload| copy_fresh(source, payload))
    }

    /// Like [`Inbox::write_file`], but first clears an earlier share through
    /// `clear`, and only once `source` is a regular file within
    /// [`FILE_MAX_BYTES`]: an item that fails either check clears nothing.
    pub fn land_file(&self, clear: &ClearOnce, source: &Path, name: &str, created: i64) -> Landing {
        if let Err(err) = file_checks(source) {
            return Landing {
                cleared: Ok(None),
                written: Err(err),
            };
        }
        let cleared = clear.clear(self);
        Landing {
            cleared,
            written: self.write_file(source, name, created),
        }
    }

    /// Writes a file item shared as `name` at `created` milliseconds whose
    /// payload `fill` writes at the path it is given, and returns its id. The
    /// manifest lands only after `fill` returns.
    ///
    /// # Errors
    ///
    /// Fails when the manifest would be over [`MANIFEST_MAX_BYTES`], when
    /// `fill` fails, or when the manifest cannot be written; the payload is
    /// then removed. Fails with [`WriteError::Replaced`] when the payload is
    /// no longer a regular file once `fill` returns or once the manifest has
    /// landed (a later share cleared the inbox meanwhile); the manifest and
    /// payload are then removed too. A clear landing between the last check
    /// and the return is not caught: there is no lock between processes.
    pub fn write_with<F>(&self, name: &str, created: i64, fill: F) -> Result<String, WriteError>
    where
        F: FnOnce(&Path) -> io::Result<()>,
    {
        let id = new_id();
        let name = plain_name(name);
        let json = manifest_json(&id, Item::File { name: &name }, created)?;
        fs::create_dir_all(&self.dir)?;
        let payload = self.dir.join(format!("{id}.bin"));
        let placed = fill(&payload)
            .map_err(WriteError::from)
            .and_then(|()| payload_check(&payload))
            .and_then(|()| self.place_manifest(&id, &json))
            .and_then(|()| self.confirm_payload(&id));
        if let Err(err) = placed {
            remove_quietly(&payload);
            return Err(err);
        }
        Ok(id)
    }

    /// Lands `json` as `{id}.json`: written whole to `{id}.json.tmp`, then
    /// renamed; a failure removes the temporary file.
    fn place_manifest(&self, id: &str, json: &[u8]) -> Result<(), WriteError> {
        let tmp = self.dir.join(format!("{id}.json.tmp"));
        let landed = self.dir.join(format!("{id}.json"));
        let written = write_synced(&tmp, json).and_then(|()| fs::rename(&tmp, &landed));
        if let Err(err) = written {
            remove_quietly(&tmp);
            return Err(err.into());
        }
        Ok(())
    }

    /// Checks that the item `id`, whose manifest has landed, still has its
    /// payload `{id}.bin` as a regular file; when it does not, removes the
    /// manifest and fails with [`WriteError::Replaced`].
    fn confirm_payload(&self, id: &str) -> Result<(), WriteError> {
        let checked = payload_check(&self.dir.join(format!("{id}.bin")));
        if checked.is_err() {
            remove_quietly(&self.dir.join(format!("{id}.json")));
        }
        checked
    }

    /// Removes every file an earlier share left, so the share being written
    /// is the only one pending: finished items and writes still in flight
    /// (a `.tmp` manifest, a payload whose manifest has not landed) alike, as
    /// an earlier share's write that lands later finds its payload gone and
    /// removes its own manifest. Returns how many manifests were removed.
    ///
    /// # Errors
    ///
    /// Fails with the first file that could not be removed, after removing
    /// the other files.
    pub fn clear(&self) -> io::Result<usize> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(err),
        };
        let mut failure = None;
        let mut removed = 0;
        for (path, manifest) in inbox_files(entries) {
            match fs::remove_file(&path) {
                Ok(()) => removed += usize::from(manifest),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => {
                    failure.get_or_insert(err);
                }
            }
        }
        match failure {
            Some(err) => Err(err),
            None => Ok(removed),
        }
    }
}

/// The files among `entries`, each with whether it is a finished manifest:
/// every regular file, payloads and `.tmp` files before the manifests.
fn inbox_files(entries: fs::ReadDir) -> Vec<(PathBuf, bool)> {
    let mut files: Vec<(PathBuf, bool)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let manifest = path.extension().is_some_and(|ext| ext == "json");
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            files.push((path, manifest));
        }
    }
    files.sort_by_key(|(_, manifest)| *manifest);
    files
}

/// A text item's fresh id and its manifest bytes.
fn text_manifest(
    kind: TextKind,
    text: &str,
    created: i64,
) -> Result<(String, Vec<u8>), WriteError> {
    let id = new_id();
    let item = match kind {
        TextKind::Text => Item::Text(text),
        TextKind::Url => Item::Url(text),
    };
    let json = manifest_json(&id, item, created)?;
    Ok((id, json))
}

/// The checks a file passes before it is written: `source` is a regular
/// file of at most [`FILE_MAX_BYTES`].
fn file_checks(source: &Path) -> Result<(), WriteError> {
    let meta = fs::metadata(source)?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the source is not a regular file",
        )
        .into());
    }
    if !fits(meta.len()) {
        return Err(WriteError::TooLarge(meta.len()));
    }
    Ok(())
}

/// Whether the payload at `path` is still a regular file, read without
/// following a link; [`WriteError::Replaced`] when it is not.
fn payload_check(path: &Path) -> Result<(), WriteError> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        Ok(())
    } else {
        Err(WriteError::Replaced)
    }
}

/// Copies the file at `source` into a new file at `dest` and flushes it
/// to disk; the new file's times are its own, so a fresh payload never looks
/// a day old to the app's orphan sweep.
fn copy_fresh(source: &Path, dest: &Path) -> io::Result<()> {
    let mut from = fs::File::open(source)?;
    let mut to = fs::File::create(dest)?;
    io::copy(&mut from, &mut to)?;
    to.sync_all()
}

/// Writes `bytes` to a new file at `path` and flushes it to disk.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Removes the file at `path`, if there is one; a failure is passed over,
/// as the item already failed.
fn remove_quietly(path: &Path) {
    drop(fs::remove_file(path));
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    use serde_json::{Value, json};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("rt-ios-share-{}-{tag}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create test dir");
            Self(path)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .expect("list the test dir")
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn parsed(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).expect("the manifest is JSON")
    }

    #[test]
    fn classify_picks_each_providers_kind() {
        let rows: [(&[&str], Option<ItemKind>); 6] = [
            (&["public.url"], Some(ItemKind::Url)),
            (&["public.plain-text", "public.text"], Some(ItemKind::Text)),
            (
                &["public.plain-text", "public.file-url"],
                Some(ItemKind::File),
            ),
            (&["public.jpeg", "public.image"], Some(ItemKind::File)),
            (&["public.file-url"], Some(ItemKind::File)),
            (&[], None),
        ];
        for (types, kind) in rows {
            assert_eq!(classify(types), kind, "{types:?}");
        }
        assert_eq!(file_type(&["public.plain-text", "public.file-url"]), None);
        assert_eq!(
            file_type(&["public.file-url", "com.adobe.pdf"]),
            Some("com.adobe.pdf")
        );
        assert_eq!(
            classify(&["public.utf8-plain-text", "public.plain-text"]),
            Some(ItemKind::Text),
            "a text variant is still text"
        );
    }

    /// Whether `done` completed the request, and with the app opened.
    fn opens(done: Option<Completion>) -> Option<bool> {
        done.map(|completion| completion.open_app)
    }

    #[test]
    fn every_item_written_before_the_deadline_completes_once_and_opens() {
        let request = Request::new(2);
        let first = request.admit().expect("admitted");
        let second = request.admit().expect("admitted");

        assert_eq!(
            opens(request.finish(first, true)),
            None,
            "one is still in flight"
        );
        assert_eq!(opens(request.finish(second, false)), Some(true));
        assert_eq!(
            opens(request.expire()),
            None,
            "the deadline does not complete again"
        );
        assert_eq!(opens(request.backstop()), None, "nor does the backstop");
    }

    #[test]
    fn a_write_in_flight_at_the_deadline_defers_completion_and_opens_when_it_lands() {
        let request = Request::new(1);
        let write = request.admit().expect("admitted");

        assert_eq!(
            opens(request.expire()),
            None,
            "the write is still in flight"
        );
        assert_eq!(opens(request.finish(write, true)), Some(true));
    }

    #[test]
    fn a_write_in_flight_at_the_deadline_that_fails_completes_without_open() {
        let request = Request::new(2);
        let write = request.admit().expect("admitted");

        assert_eq!(
            opens(request.expire()),
            None,
            "the write is still in flight"
        );
        assert_eq!(opens(request.finish(write, false)), Some(false));
    }

    #[test]
    fn no_item_landed_completes_without_open() {
        let request = Request::new(2);
        let write = request.admit().expect("admitted");

        assert_eq!(
            opens(request.answer_without_write()),
            None,
            "one is still in flight"
        );
        assert_eq!(opens(request.finish(write, false)), Some(false));
    }

    #[test]
    fn the_deadline_with_nothing_in_flight_completes_at_once() {
        let request = Request::new(3);
        assert_eq!(opens(request.answer_without_write()), None);

        assert_eq!(opens(request.expire()), Some(false));
        assert!(request.admit().is_none(), "a later answer writes nothing");
    }

    #[test]
    fn two_writes_finishing_in_either_order_complete_once() {
        for first_lands in [true, false] {
            let request = Request::new(2);
            let first = request.admit().expect("admitted");
            let second = request.admit().expect("admitted");

            assert_eq!(
                opens(request.finish(first, first_lands)),
                None,
                "{first_lands}"
            );
            assert_eq!(
                opens(request.finish(second, !first_lands)),
                Some(true),
                "{first_lands}"
            );
        }
    }

    #[test]
    fn an_answer_after_the_deadline_is_not_admitted() {
        let request = Request::new(1);

        assert_eq!(opens(request.expire()), Some(false));
        assert!(request.admit().is_none(), "the late answer writes nothing");
        assert_eq!(opens(request.answer_without_write()), None);
    }

    #[test]
    fn the_backstop_completes_with_a_write_still_in_flight() {
        let request = Request::new(2);
        let landed = request.admit().expect("admitted");
        let stuck = request.admit().expect("admitted");
        assert_eq!(opens(request.finish(landed, true)), None);
        assert_eq!(opens(request.expire()), None, "a write is still in flight");

        assert_eq!(opens(request.backstop()), Some(true), "one item landed");
        assert_eq!(
            opens(request.finish(stuck, true)),
            None,
            "it does not complete again"
        );
    }

    #[test]
    fn a_second_finish_does_not_complete_twice() {
        let request = Request::new(1);
        let write = request.admit().expect("admitted");

        assert_eq!(opens(request.finish(write, true)), Some(true));
        assert_eq!(opens(request.finish(Admitted(()), true)), None);
    }

    #[test]
    fn a_copied_payload_is_fresh_however_old_its_source() {
        let dir = TestDir::new("fresh");
        let source = TestDir::new("fresh-source");
        let path = source.0.join("old.jpg");
        fs::write(&path, b"old bytes").expect("write the source");
        let two_days = std::time::Duration::from_hours(48);
        let then = SystemTime::now()
            .checked_sub(two_days)
            .expect("a time after the epoch");
        fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(then))
            .expect("age the source");
        let inbox = Inbox::new(dir.0.clone());

        let id = inbox
            .write_file(&path, "old.jpg", 1)
            .expect("write the file item");

        let modified = fs::metadata(dir.0.join(format!("{id}.bin")))
            .and_then(|meta| meta.modified())
            .expect("read the payload's mtime");
        let age = SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default();
        assert!(
            age < std::time::Duration::from_secs(60),
            "the payload is {age:?} old"
        );
    }

    #[test]
    fn manifest_json_has_each_kinds_shape() {
        let file =
            manifest_json("a1", Item::File { name: "IMG_1.heic" }, 5).expect("a file manifest");
        assert_eq!(
            parsed(&file),
            json!({"v": 1, "id": "a1", "kind": "file", "name": "IMG_1.heic", "payload": "a1.bin", "created": 5})
        );

        let text = manifest_json("t1", Item::Text("hello"), 7).expect("a text manifest");
        assert_eq!(
            parsed(&text),
            json!({"v": 1, "id": "t1", "kind": "text", "text": "hello", "created": 7})
        );

        let url =
            manifest_json("u1", Item::Url("https://example.com/"), 9).expect("a link manifest");
        assert_eq!(
            parsed(&url),
            json!({"v": 1, "id": "u1", "kind": "url", "text": "https://example.com/", "created": 9})
        );
    }

    #[test]
    fn a_manifest_over_the_cap_is_not_written() {
        let dir = TestDir::new("over-cap");
        let inbox = Inbox::new(dir.0.clone());
        let text = "x".repeat(MANIFEST_MAX_BYTES);

        let written = inbox.write_text(TextKind::Text, &text, 1);

        assert!(
            matches!(written, Err(WriteError::ManifestTooLarge(_))),
            "{written:?}"
        );
        assert_eq!(dir.names(), Vec::<String>::new(), "nothing is left behind");
    }

    #[test]
    fn plain_name_makes_one_file_name() {
        assert_eq!(plain_name("IMG_1.heic"), "IMG_1.heic");
        assert_eq!(plain_name("../a/b\\c:d\0e"), ".._a_b_c_d_e");
        assert_eq!(plain_name(""), "shared");
        assert_eq!(plain_name("."), "shared");
        assert_eq!(plain_name(".."), "shared");
    }

    #[test]
    fn a_file_items_payload_lands_before_its_manifest() {
        let dir = TestDir::new("order");
        let inbox = Inbox::new(dir.0.clone());

        let id = inbox
            .write_with("a/b.pdf", 3, |payload| {
                assert_eq!(
                    dir.names(),
                    Vec::<String>::new(),
                    "no manifest exists while the payload is written"
                );
                fs::write(payload, b"pdf bytes")
            })
            .expect("write the file item");

        assert_eq!(
            dir.names(),
            [format!("{id}.bin"), format!("{id}.json")],
            "no .tmp is left"
        );
        let manifest =
            parsed(&fs::read(dir.0.join(format!("{id}.json"))).expect("read the manifest"));
        assert_eq!(manifest["name"], "a_b.pdf");
        assert_eq!(manifest["payload"], format!("{id}.bin"));
        assert_eq!(
            fs::read(dir.0.join(format!("{id}.bin"))).expect("read the payload"),
            b"pdf bytes"
        );
    }

    #[test]
    fn a_failed_payload_leaves_no_manifest_and_no_payload() {
        let dir = TestDir::new("failed");
        let inbox = Inbox::new(dir.0.clone());

        let written = inbox.write_with("x.jpg", 3, |payload| {
            fs::write(payload, b"half")?;
            Err(io::Error::other("the copy broke"))
        });
        let missing = inbox.write_file(&dir.0.join("absent.jpg"), "absent.jpg", 3);

        assert!(written.is_err(), "{written:?}");
        assert!(matches!(missing, Err(WriteError::Io(_))), "{missing:?}");
        assert_eq!(dir.names(), Vec::<String>::new(), "nothing is left behind");
    }

    #[test]
    fn open_app_url_uses_the_scheme_the_app_registers() {
        let plist = include_str!("../../ios/Info.plist");
        let key = plist
            .find("<key>CFBundleURLSchemes</key>")
            .expect("the app registers URL schemes");
        let rest = &plist[key..];
        let end = rest.find("</array>").expect("the schemes array closes");
        assert!(
            rest[..end].contains("<string>rustling-tulip</string>"),
            "the app registers the rustling-tulip scheme"
        );
        assert!(
            OPEN_APP_URL.starts_with("rustling-tulip://"),
            "{OPEN_APP_URL}"
        );
    }

    #[test]
    fn a_file_over_64_mib_is_skipped() {
        assert!(fits(0));
        assert!(fits(FILE_MAX_BYTES));
        assert!(!fits(FILE_MAX_BYTES + 1));
        assert_eq!(FILE_MAX_BYTES, 64 * 1024 * 1024);
    }

    #[test]
    fn write_file_copies_the_source_and_text_lands_alone() {
        let dir = TestDir::new("copy");
        let source = TestDir::new("copy-source");
        fs::write(source.0.join("note.txt"), b"note").expect("write the source");
        let inbox = Inbox::new(dir.0.join("ShareInbox"));

        let file = inbox
            .write_file(&source.0.join("note.txt"), "note.txt", 4)
            .expect("write the file item");
        let link = inbox
            .write_text(TextKind::Url, "https://example.com/", 5)
            .expect("write the link item");

        assert_eq!(
            fs::read(inbox.dir().join(format!("{file}.bin"))).expect("read the payload"),
            b"note"
        );
        assert!(inbox.dir().join(format!("{link}.json")).is_file());
        assert!(
            !inbox.dir().join(format!("{link}.bin")).exists(),
            "a link has no payload"
        );
        assert_ne!(file, link, "each item has its own id");
        assert_eq!(file.len(), 32);
        assert!(file.chars().all(|ch| ch.is_ascii_hexdigit()));
    }

    #[test]
    fn clear_removes_earlier_items_and_their_payloads() {
        let dir = TestDir::new("clear");
        let inbox = Inbox::new(dir.0.clone());
        let file = inbox
            .write_with("notes.txt", 3, |payload| fs::write(payload, b"hello"))
            .expect("write the file item");
        let text = inbox
            .write_text(TextKind::Text, "hi", 4)
            .expect("write the text item");

        let removed = inbox.clear().expect("clear the inbox");

        assert_eq!(removed, 2, "{file} and {text} are removed");
        assert_eq!(
            dir.names(),
            Vec::<String>::new(),
            "no manifest or payload is left"
        );
    }

    /// An earlier share's file and text items in `inbox`, as the inbox's
    /// sorted file names.
    fn earlier_share(dir: &TestDir, inbox: &Inbox) -> Vec<String> {
        inbox
            .write_with("earlier.txt", 1, |payload| fs::write(payload, b"earlier"))
            .expect("write the earlier file item");
        inbox
            .write_text(TextKind::Text, "earlier", 2)
            .expect("write the earlier text item");
        let names = dir.names();
        assert_eq!(names.len(), 3, "{names:?}");
        names
    }

    #[test]
    fn clear_removes_a_write_in_flight() {
        let dir = TestDir::new("clear-tmp");
        let inbox = Inbox::new(dir.0.clone());
        fs::write(dir.0.join("w1.json.tmp"), b"{}").expect("write a tmp manifest");
        fs::write(dir.0.join("w2.bin"), b"half").expect("write a lone payload");

        let removed = inbox.clear().expect("clear the inbox");

        assert_eq!(removed, 0, "no finished manifest is removed");
        assert_eq!(
            dir.names(),
            Vec::<String>::new(),
            "the write in flight is removed"
        );
    }

    #[test]
    fn a_payload_cleared_during_its_copy_lands_no_manifest() {
        let dir = TestDir::new("cleared-copy");
        let inbox = Inbox::new(dir.0.clone());

        let written = inbox.write_with("x.jpg", 3, |payload| {
            fs::write(payload, b"bytes")?;
            fs::remove_file(payload)
        });

        assert!(matches!(written, Err(WriteError::Replaced)), "{written:?}");
        assert_eq!(dir.names(), Vec::<String>::new(), "nothing is left behind");
    }

    #[test]
    fn a_payload_cleared_after_its_rename_removes_the_manifest() {
        let dir = TestDir::new("cleared-rename");
        let inbox = Inbox::new(dir.0.clone());
        fs::write(dir.0.join("p1.json"), b"{}").expect("write a manifest alone");
        fs::write(dir.0.join("p2.json"), b"{}").expect("write a manifest");
        fs::write(dir.0.join("p2.bin"), b"bytes").expect("write its payload");

        let alone = inbox.confirm_payload("p1");
        let whole = inbox.confirm_payload("p2");

        assert!(matches!(alone, Err(WriteError::Replaced)), "{alone:?}");
        assert!(whole.is_ok(), "{whole:?}");
        assert_eq!(
            dir.names(),
            ["p2.bin", "p2.json"],
            "only the manifest without its payload is removed"
        );
    }

    #[test]
    fn land_file_over_the_cap_clears_nothing() {
        let dir = TestDir::new("land-cap");
        let source = TestDir::new("land-cap-source");
        let inbox = Inbox::new(dir.0.clone());
        let before = earlier_share(&dir, &inbox);
        let big = source.0.join("big.bin");
        fs::File::create(&big)
            .and_then(|file| file.set_len(FILE_MAX_BYTES + 1))
            .expect("make a file over the cap");
        let once = ClearOnce::default();

        let landing = inbox.land_file(&once, &big, "big.bin", 5);

        assert!(
            matches!(landing.written, Err(WriteError::TooLarge(_))),
            "{:?}",
            landing.written
        );
        assert!(matches!(landing.cleared, Ok(None)), "{:?}", landing.cleared);
        assert_eq!(dir.names(), before, "the earlier share stays");
        assert_eq!(
            once.clear(&inbox).expect("clear later"),
            Some(2),
            "the clear is still the next item's"
        );
    }

    #[test]
    fn land_file_of_a_missing_source_clears_nothing() {
        let dir = TestDir::new("land-missing");
        let inbox = Inbox::new(dir.0.clone());
        let before = earlier_share(&dir, &inbox);
        let once = ClearOnce::default();

        let landing = inbox.land_file(&once, &dir.0.join("absent.jpg"), "absent.jpg", 5);

        assert!(
            matches!(landing.written, Err(WriteError::Io(_))),
            "{:?}",
            landing.written
        );
        assert!(matches!(landing.cleared, Ok(None)), "{:?}", landing.cleared);
        assert_eq!(dir.names(), before, "the earlier share stays");
    }

    #[test]
    fn land_text_over_the_manifest_cap_clears_nothing() {
        let dir = TestDir::new("land-text-cap");
        let inbox = Inbox::new(dir.0.clone());
        let before = earlier_share(&dir, &inbox);
        let once = ClearOnce::default();
        let text = "x".repeat(MANIFEST_MAX_BYTES);

        let landing = inbox.land_text(&once, TextKind::Text, &text, 5);

        assert!(
            matches!(landing.written, Err(WriteError::ManifestTooLarge(_))),
            "{:?}",
            landing.written
        );
        assert!(matches!(landing.cleared, Ok(None)), "{:?}", landing.cleared);
        assert_eq!(dir.names(), before, "the earlier share stays");
    }

    #[test]
    fn land_file_clears_then_writes() {
        let dir = TestDir::new("land-file");
        let source = TestDir::new("land-file-source");
        let inbox = Inbox::new(dir.0.clone());
        earlier_share(&dir, &inbox);
        let note = source.0.join("note.txt");
        fs::write(&note, b"note").expect("write the source");
        let once = ClearOnce::default();

        let landing = inbox.land_file(&once, &note, "note.txt", 5);

        let id = landing.written.expect("the file lands");
        assert!(
            matches!(landing.cleared, Ok(Some(2))),
            "{:?}",
            landing.cleared
        );
        assert_eq!(
            dir.names(),
            [format!("{id}.bin"), format!("{id}.json")],
            "only the new item is left"
        );
    }

    #[test]
    fn clear_once_clears_only_the_first_time() {
        let dir = TestDir::new("clear-once");
        let inbox = Inbox::new(dir.0.clone());
        inbox
            .write_with("notes.txt", 3, |payload| fs::write(payload, b"hello"))
            .expect("write the earlier file item");
        let once = ClearOnce::default();

        let first = once.clear(&inbox).expect("the first call clears");

        assert_eq!(first, Some(1), "the earlier item is removed");
        let own = inbox
            .write_text(TextKind::Text, "hi", 4)
            .expect("write this share's item");
        let second = once.clear(&inbox).expect("a later call does not fail");

        assert_eq!(second, None, "a later call clears nothing");
        assert_eq!(
            dir.names(),
            vec![format!("{own}.json")],
            "this share's own item is left alone"
        );
    }
}
