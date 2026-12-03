//! The usage scan: each assistant message the agent's transcripts record,
//! weighed at its model's API list prices and added to its UTC hour, keyed by
//! the working folder it was sent from and its conversation.
//!
//! The weights are `usage-weights.json` in the account store root, and where
//! each transcript's read stopped is `usage-weights-state.json` beside it.
//!
//! Only the daemon's scan loop writes them, one scan at a time across
//! processes (each holds `usage-weights.lock` in the root; a scan that finds
//! it held reads nothing), never once shutdown has begun, and only
//! after a scan that read something: the weights first, then the state, each
//! atomically through a temp file beside it renamed over it, both stamped
//! with one scan generation. A pair whose generations differ (a crash between
//! the two writes), or either file that does not parse, is renamed aside to
//! `<name>.broken-<unix secs>.json` and the scan starts afresh; neither is
//! ever written over in place.
//!
//! A transcript is read from where its last read stopped to its last complete
//! line, so a line the agent is still writing waits for the next scan; one
//! shorter than that is read again from its start. A first scan, with no
//! state, reads every transcript whole but counts only the lines stamped in
//! or after its current UTC hour, which the state keeps as `since`.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, BufRead as _, BufReader, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use agent_api::accounts::{UsageScan, UsageWeight, UsageWeights};
use claude_accounts::{FileLock, FileLockGuard, LockError};
use jiff::{SignedDuration, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::pricing::{self, Usage};

/// The weights' file name in the account store root.
pub(crate) const WEIGHTS_FILE: &str = "usage-weights.json";

/// The scan state's file name in the account store root.
pub(crate) const STATE_FILE: &str = "usage-weights-state.json";

/// The lock file one scan holds in the account store root while it runs.
pub(crate) const LOCK_FILE: &str = "usage-weights.lock";

/// Where one scan reads and writes, its time, and whether shutdown has begun.
pub(crate) struct ScanSite<'a> {
    /// The account store root, which holds the weights and the state.
    pub(crate) root: &'a Path,
    /// The agent's projects folder, which holds the transcripts.
    pub(crate) projects: &'a Path,
    pub(crate) now: Timestamp,
    /// Whether the service's shutdown has begun: the scan stops, writing
    /// nothing.
    pub(crate) stopping: &'a dyn Fn() -> bool,
}

/// Both files' schema version.
const SCHEMA_VERSION: u64 = 1;

/// How long an hour stays in the weights: 400 days.
const KEEP: SignedDuration = SignedDuration::from_hours(400 * 24);

/// Seconds in one hour.
const HOUR_SECS: i64 = 3600;

/// How many message ids each transcript remembers with the weight counted
/// for them.
const RECENT_IDS: usize = 256;

/// The text every line with a usage holds, so a line without one is not
/// parsed.
const USAGE_KEY: &[u8] = b"\"usage\"";

/// A weight's key: the working folder and the conversation.
type Key = (String, String);

/// The weights per UTC hour, by the hour's start (RFC 3339), and per key.
type Hours = BTreeMap<String, BTreeMap<Key, f64>>;

/// One weight as the weights file holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct WeightEntry {
    cwd: String,
    conversation: String,
    usd: f64,
}

/// The weights file: per UTC hour, one entry per (cwd, conversation).
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WeightsFile {
    schema_version: u64,
    /// The scan that wrote it; the state file of the same scan carries the
    /// same one.
    generation: u64,
    hours: BTreeMap<String, Vec<WeightEntry>>,
}

/// The state file: where each transcript's read stopped.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StateFile {
    schema_version: u64,
    generation: u64,
    /// The UTC hour the first scan counted from; earlier lines are skipped.
    since: String,
    /// The byte past the last complete line read, by the transcript's path
    /// under the projects folder, `/`-separated.
    offsets: BTreeMap<String, u64>,
    /// Each transcript's latest message ids with the weight counted for
    /// them, by the same path.
    #[serde(default)]
    recent: BTreeMap<String, Recent>,
}

/// A transcript's latest message ids, oldest first, each with the weight
/// counted for it; written as an array of `[id, usd]` pairs.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
struct Recent(VecDeque<(String, f64)>);

impl Recent {
    /// Counts message `id` at `weight`, returning what it adds: all of
    /// `weight` for an id not remembered, else how far it passes the weight
    /// already counted, never below 0. Past [`RECENT_IDS`] the oldest id is
    /// forgotten.
    fn count(&mut self, id: &str, weight: f64) -> f64 {
        if let Some((_, counted)) = self.0.iter_mut().find(|(known, _)| known == id) {
            let added = (weight - *counted).max(0.0);
            *counted = counted.max(weight);
            return added;
        }
        self.0.push_back((id.to_owned(), weight));
        if self.0.len() > RECENT_IDS {
            self.0.pop_front();
        }
        weight
    }
}

/// The fields of one transcript line the scan reads.
#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    message: Option<Message>,
}

/// An assistant line's message.
#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<RawUsage>,
}

/// A message's token counts, each missing one counting 0.
#[derive(Deserialize)]
struct RawUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation: Option<RawSplit>,
}

/// A message's cache writes by cache lifetime.
#[derive(Deserialize)]
struct RawSplit {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

impl RawUsage {
    fn usage(&self) -> Usage {
        let split = self.cache_creation.as_ref().map(|split| {
            (
                split.ephemeral_5m_input_tokens.unwrap_or(0),
                split.ephemeral_1h_input_tokens.unwrap_or(0),
            )
        });
        Usage {
            input: self.input_tokens.unwrap_or(0),
            output: self.output_tokens.unwrap_or(0),
            cache_read: self.cache_read_input_tokens.unwrap_or(0),
            cache_creation: self.cache_creation_input_tokens.unwrap_or(0),
            cache_split: split,
        }
    }
}

/// One weighed assistant line.
struct Weighed {
    at: Timestamp,
    cwd: String,
    usd: f64,
    id: Option<String>,
}

/// A transcript the walk found.
struct Transcript {
    path: PathBuf,
    /// Its path under the projects folder, `/`-separated: the state's key
    /// for it, the same however the projects folder is spelled.
    key: String,
    /// The conversation it belongs to: its stem, or its parent's for a
    /// subagent transcript.
    conversation: String,
    length: u64,
}

/// What reading one transcript did.
#[derive(Default)]
struct Advance {
    lines: u64,
    moved: bool,
}

/// A stored file as it was found.
enum Stored<T> {
    Missing,
    Read(T),
    Broken,
}

/// One scan's weights and state, as they are loaded and then advanced.
struct Pass {
    hours: Hours,
    state: StateFile,
    since: Timestamp,
    generation: u64,
}

/// One scan of the transcripts under `projects` at `now` into the weights
/// and state in `root`: what it read. A scan that read nothing new writes
/// nothing.
///
/// # Errors
///
/// A stored file could not be read or set aside, or the pair could not be
/// written.
pub(crate) fn scan(site: &ScanSite<'_>) -> io::Result<UsageScan> {
    let found = transcripts(site.projects);
    scan_found(site, &found)
}

/// [`scan`] over the transcripts the walk `found`, under the scan lock: a
/// scan that finds another holding it reads and writes nothing, and so does
/// one that sees shutdown begin before it writes.
fn scan_found(site: &ScanSite<'_>, found: &[Transcript]) -> io::Result<UsageScan> {
    let Some(_lock) = take_lock(site.root)? else {
        tracing::debug!("another usage scan holds the lock; this one reads nothing");
        return Ok(UsageScan::default());
    };
    let mut pass = Pass::open(site.root, site.now)?;
    let dropped = pass.drop_missing(site.projects);
    let Some((read, moved)) = pass.read_all(found, site.stopping) else {
        tracing::debug!("shutdown began during the usage scan; it writes nothing");
        return Ok(UsageScan::default());
    };
    if dropped || moved {
        pass.write(site.root, site.now)?;
    }
    tracing::debug!(lines = read.lines, files = read.files, "the usage scan ran");
    Ok(read)
}

/// The scan lock, held while it lives.
struct ScanLock {
    /// `None` where the platform has no file lock.
    _guard: Option<FileLockGuard>,
}

/// Takes the scan lock in `root` (made when missing) without waiting;
/// `None` when another scan holds it.
fn take_lock(root: &Path) -> io::Result<Option<ScanLock>> {
    fs::create_dir_all(root)?;
    match FileLock::acquire(&root.join(LOCK_FILE), Duration::ZERO) {
        Ok(guard) => Ok(Some(ScanLock {
            _guard: Some(guard),
        })),
        Err(LockError::Timeout) => Ok(None),
        Err(LockError::Unsupported) => Ok(Some(ScanLock { _guard: None })),
        Err(LockError::Io(error)) => Err(error),
        Err(error) => Err(io::Error::other(error)),
    }
}

/// The weights saved in `root`; none when there is no file.
///
/// # Errors
///
/// The file could not be read, or does not parse.
pub(crate) fn read_weights(root: &Path) -> io::Result<UsageWeights> {
    let file = match load::<WeightsFile>(&root.join(WEIGHTS_FILE))? {
        Stored::Missing => return Ok(UsageWeights::default()),
        Stored::Read(file) if file.schema_version == SCHEMA_VERSION => file,
        Stored::Read(_) | Stored::Broken => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the usage weights do not parse",
            ));
        }
    };
    let hours = file
        .hours
        .into_iter()
        .map(|(hour, entries)| {
            let weights = entries
                .into_iter()
                .map(|entry| UsageWeight {
                    cwd: entry.cwd,
                    conversation: entry.conversation,
                    usd: entry.usd,
                })
                .collect();
            (hour, weights)
        })
        .collect();
    Ok(UsageWeights { hours })
}

impl Pass {
    /// The pair in `root`, or a first scan's empty one at `now`'s hour when
    /// there is none or it was set aside ([`load_pair`]).
    fn open(root: &Path, now: Timestamp) -> io::Result<Self> {
        let hour = hour_start(now);
        let (weights, state) = load_pair(root, now)?.unwrap_or_else(|| {
            let weights = WeightsFile {
                schema_version: SCHEMA_VERSION,
                generation: 0,
                hours: BTreeMap::new(),
            };
            let state = StateFile {
                schema_version: SCHEMA_VERSION,
                generation: 0,
                since: hour.to_string(),
                offsets: BTreeMap::new(),
                recent: BTreeMap::new(),
            };
            (weights, state)
        });
        let since = state.since.parse().unwrap_or(hour);
        let mut hours = Hours::new();
        for (hour, entries) in weights.hours {
            let slot = hours.entry(hour).or_default();
            for entry in entries {
                *slot.entry((entry.cwd, entry.conversation)).or_default() += entry.usd;
            }
        }
        Ok(Self {
            hours,
            generation: weights.generation.max(state.generation),
            state,
            since,
        })
    }

    /// Forgets every transcript that is no longer under `projects`: one whose
    /// own path is not found, never one a walk merely did not list; whether
    /// any was.
    fn drop_missing(&mut self, projects: &Path) -> bool {
        let gone = |key: &String| {
            fs::symlink_metadata(projects.join(key))
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        };
        let before = self.state.offsets.len() + self.state.recent.len();
        self.state.offsets.retain(|key, _| !gone(key));
        self.state.recent.retain(|key, _| !gone(key));
        self.state.offsets.len() + self.state.recent.len() != before
    }

    /// Reads each of `found` on ([`Pass::read`]): what was read and whether
    /// any read moved on; `None` once `stopping` says shutdown began, checked
    /// before each transcript and once more after the last.
    fn read_all(
        &mut self,
        found: &[Transcript],
        stopping: &dyn Fn() -> bool,
    ) -> Option<(UsageScan, bool)> {
        let mut read = UsageScan::default();
        let mut moved = false;
        for transcript in found {
            if stopping() {
                return None;
            }
            let advance = self.read(transcript);
            read.lines += advance.lines;
            read.files += u64::from(advance.moved);
            moved |= advance.moved;
        }
        (!stopping()).then_some((read, moved))
    }

    /// Reads `transcript` on from where its last read stopped, weighing each
    /// complete line into the hours.
    fn read(&mut self, transcript: &Transcript) -> Advance {
        let known = self
            .state
            .offsets
            .get(&transcript.key)
            .copied()
            .unwrap_or(0);
        if transcript.length == known {
            return Advance::default();
        }
        let start = if transcript.length < known {
            tracing::warn!(
                path = %transcript.path.display(),
                "a transcript is shorter than where its last read stopped; it is read again from its start"
            );
            0
        } else {
            known
        };
        let recent = self.state.recent.entry(transcript.key.clone()).or_default();
        let hours = &mut self.hours;
        let since = self.since;
        let (offset, lines) = read_lines(&transcript.path, start, |bytes| {
            count_line(bytes, since, &transcript.conversation, recent, hours);
        });
        self.state.offsets.insert(transcript.key.clone(), offset);
        Advance {
            lines,
            moved: offset != known,
        }
    }

    /// Writes the weights, pruned at `now`, then the state, both stamped with
    /// the next generation.
    fn write(mut self, root: &Path, now: Timestamp) -> io::Result<()> {
        if let Ok(cutoff) = now.checked_sub(KEEP) {
            self.hours
                .retain(|hour, _| hour.parse::<Timestamp>().is_ok_and(|start| start >= cutoff));
        }
        let generation = self.generation.wrapping_add(1);
        let hours = self
            .hours
            .into_iter()
            .map(|(hour, keys)| {
                let entries = keys
                    .into_iter()
                    .map(|((cwd, conversation), usd)| WeightEntry {
                        cwd,
                        conversation,
                        usd,
                    })
                    .collect();
                (hour, entries)
            })
            .collect();
        let weights = WeightsFile {
            schema_version: SCHEMA_VERSION,
            generation,
            hours,
        };
        self.state.generation = generation;
        fs::create_dir_all(root)?;
        write_atomic(&root.join(WEIGHTS_FILE), &weights)?;
        write_atomic(&root.join(STATE_FILE), &self.state)
    }
}

/// The weights and state in `root` when both are there, parse and carry one
/// generation; `None` for a first scan: neither is there, or the pair was
/// renamed aside at `now` (a torn or corrupt pair, or one file alone).
fn load_pair(root: &Path, now: Timestamp) -> io::Result<Option<(WeightsFile, StateFile)>> {
    let weights_path = root.join(WEIGHTS_FILE);
    let state_path = root.join(STATE_FILE);
    let weights = load::<WeightsFile>(&weights_path)?;
    let state = load::<StateFile>(&state_path)?;
    match (weights, state) {
        (Stored::Missing, Stored::Missing) => Ok(None),
        (Stored::Read(weights), Stored::Read(state)) if usable(&weights, &state) => {
            Ok(Some((weights, state)))
        }
        _ => {
            set_aside(&weights_path, now)?;
            set_aside(&state_path, now)?;
            tracing::warn!(
                root = %root.display(),
                "the usage weights and their scan state did not match or did not parse; both were renamed aside and the scan starts afresh"
            );
            Ok(None)
        }
    }
}

/// Whether a loaded pair can be scanned on from.
fn usable(weights: &WeightsFile, state: &StateFile) -> bool {
    weights.schema_version == SCHEMA_VERSION
        && state.schema_version == SCHEMA_VERSION
        && weights.generation == state.generation
        && state.since.parse::<Timestamp>().is_ok()
        && state
            .offsets
            .keys()
            .chain(state.recent.keys())
            .all(|key| is_relative_key(key))
}

/// Whether `key` is a path under the projects folder: plain names only, so a
/// state keyed by absolute paths is not scanned on from.
fn is_relative_key(key: &str) -> bool {
    Path::new(key)
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
}

/// The file at `path`: missing, read, or there but not parsing.
fn load<T: DeserializeOwned>(path: &Path) -> io::Result<Stored<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).map_or(Stored::Broken, Stored::Read)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Stored::Missing),
        Err(error) => Err(error),
    }
}

/// Renames the file at `path` to `<stem>.broken-<unix secs>.json` beside it;
/// a file that is not there is left alone.
fn set_aside(path: &Path, now: Timestamp) -> io::Result<()> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let aside = path.with_file_name(format!("{stem}.broken-{}.json", now.as_second()));
    match fs::rename(path, &aside) {
        Ok(()) => {
            tracing::warn!(path = %path.display(), aside = %aside.display(), "a usage weights file was renamed aside");
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Every `*.jsonl` file at any depth under `projects`, reached through no
/// link, with its length, in key order. A folder that is not there holds
/// none; one that cannot be listed is skipped, with a warning.
fn transcripts(projects: &Path) -> Vec<Transcript> {
    let mut found = Vec::new();
    let mut folders = vec![projects.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in list(&folder) {
            visit(projects, &entry, &mut folders, &mut found);
        }
    }
    found.sort_by(|left, right| left.key.cmp(&right.key));
    found
}

/// The entries of `folder`; none when it is not there or cannot be listed,
/// the latter with a warning.
fn list(folder: &Path) -> Vec<fs::DirEntry> {
    match fs::read_dir(folder) {
        Ok(entries) => entries.flatten().collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            tracing::warn!(%error, folder = %folder.display(), "a transcript folder could not be listed");
            Vec::new()
        }
    }
}

/// Queues `entry` on `folders` when it is a folder, or adds it to `found`
/// when it is a `*.jsonl` file under `projects`; a link is neither.
fn visit(
    projects: &Path,
    entry: &fs::DirEntry,
    folders: &mut Vec<PathBuf>,
    found: &mut Vec<Transcript>,
) {
    let Ok(kind) = entry.file_type() else {
        return;
    };
    let path = entry.path();
    if kind.is_dir() {
        folders.push(path);
        return;
    }
    if !kind.is_file()
        || path
            .extension()
            .is_none_or(|extension| extension != "jsonl")
    {
        return;
    }
    let Ok(metadata) = entry.metadata() else {
        return;
    };
    found.extend(transcript(projects, path, metadata.len()));
}

/// The state's key for `path`: its path under `projects`, `/`-separated, so
/// a different spelling of the projects folder names the same entry; `None`
/// for a path outside it or not UTF-8.
fn key_of(projects: &Path, path: &Path) -> Option<String> {
    let segments: Option<Vec<&str>> = path
        .strip_prefix(projects)
        .ok()?
        .components()
        .map(|component| match component {
            Component::Normal(segment) => segment.to_str(),
            _ => None,
        })
        .collect();
    Some(segments?.join("/"))
}

/// The transcript at `path` under `projects`, `length` bytes long: its
/// conversation is its stem, or, for a subagent's
/// (`<conversation>/subagents/<agent>.jsonl`), its parent's. `None` when it
/// has no key ([`key_of`]).
fn transcript(projects: &Path, path: PathBuf, length: u64) -> Option<Transcript> {
    let name = |path: Option<&Path>| {
        path.and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
    };
    let folder = path.parent();
    let conversation = if name(folder).as_deref() == Some("subagents") {
        name(folder.and_then(Path::parent))
    } else {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
    };
    Some(Transcript {
        key: key_of(projects, &path)?,
        conversation: conversation.unwrap_or_default(),
        path,
        length,
    })
}

/// Reads `path` from `start` to its last complete line, handing each line
/// to `each`: the offset past the last complete line, and the lines read. A
/// read that fails stops there, with a warning.
fn read_lines(path: &Path, start: u64, mut each: impl FnMut(&[u8])) -> (u64, u64) {
    let mut offset = start;
    let mut lines = 0;
    let opened =
        File::open(path).and_then(|mut file| file.seek(SeekFrom::Start(start)).map(|_| file));
    let mut reader = match opened {
        Ok(file) => BufReader::new(file),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "a transcript could not be read for the usage weights");
            return (offset, lines);
        }
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(read) if read > 0 && line.last() == Some(&b'\n') => {
                offset += read as u64;
                lines += 1;
                each(&line);
            }
            Ok(_) => return (offset, lines),
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "a transcript read stopped early");
                return (offset, lines);
            }
        }
    }
}

/// Adds one line's weight ([`weigh`]) to `hours` at its hour, its `cwd` and
/// `conversation`; a message id `recent` remembers adds only what it weighs
/// past what was counted for it.
fn count_line(
    bytes: &[u8],
    since: Timestamp,
    conversation: &str,
    recent: &mut Recent,
    hours: &mut Hours,
) {
    if !bytes
        .windows(USAGE_KEY.len())
        .any(|window| window == USAGE_KEY)
    {
        return;
    }
    let Ok(line) = serde_json::from_slice::<Line>(bytes) else {
        return;
    };
    let Some(weighed) = weigh(line, since) else {
        return;
    };
    let added = match &weighed.id {
        Some(id) => recent.count(id, weighed.usd),
        None => weighed.usd,
    };
    if added <= 0.0 {
        return;
    }
    let key = (weighed.cwd, conversation.to_owned());
    *hours
        .entry(hour_start(weighed.at).to_string())
        .or_default()
        .entry(key)
        .or_default() += added;
}

/// An assistant line stamped at or after `since`, weighed at its model's
/// list prices; `None` for any other line, and for a model the price table
/// does not know. A line with no `cwd` has the empty one.
fn weigh(line: Line, since: Timestamp) -> Option<Weighed> {
    if line.kind.as_deref() != Some("assistant") {
        return None;
    }
    let at = stamped(line.timestamp.as_deref(), since)?;
    let message = line.message?;
    let usd = price(&message)?;
    Some(Weighed {
        at,
        cwd: line.cwd.unwrap_or_default(),
        usd,
        id: message.id,
    })
}

/// The time `stamp` names when it parses and is not before `since`.
fn stamped(stamp: Option<&str>, since: Timestamp) -> Option<Timestamp> {
    let at: Timestamp = stamp?.parse().ok()?;
    (at >= since).then_some(at)
}

/// What `message` costs at its model's list prices; `None` without a usage
/// or a model, or for a model the price table does not know.
fn price(message: &Message) -> Option<f64> {
    let usage = message.usage.as_ref()?.usage();
    pricing::cost_usd(message.model.as_deref()?, &usage)
}

/// The start of the UTC hour `at` falls in.
fn hour_start(at: Timestamp) -> Timestamp {
    let start = at.as_second().div_euclid(HOUR_SECS) * HOUR_SECS;
    Timestamp::from_second(start).unwrap_or(at)
}

/// Writes `value` to a temp file beside `path`, flushed to disk, and renames
/// it over `path`.
fn write_atomic(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let text = serde_json::to_vec(value).map_err(io::Error::other)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let written = write_temp(&temp, &text).and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

/// Creates `temp`, writes `bytes` to it and flushes it to disk.
fn write_temp(temp: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(temp)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::{LOCK_FILE, STATE_FILE, ScanSite, WEIGHTS_FILE, read_weights, scan, scan_found};
    use agent_api::accounts::{UsageScan, UsageWeight, UsageWeights};
    use agent_api::{AccountsConfig, AccountsService};
    use jiff::{SignedDuration, Timestamp};
    use serde_json::{Value, json};
    use std::io::Write as _;
    use std::path::{Path, PathBuf};

    /// Mid-hour on a November day.
    const NOW: &str = "2026-11-15T10:20:00Z";
    /// The hour `NOW` falls in.
    const HOUR: &str = "2026-11-15T10:00:00Z";
    /// The working folder the test lines name.
    const CWD: &str = "D:\\work\\repo";
    /// The model the test lines name: $4 input, $20 output per million.
    const OPUS: &str = "claude-opus-5-5";

    fn at(text: &str) -> Timestamp {
        text.parse().expect("the test's time parses")
    }

    /// A scratch store root and a projects folder under a scratch agent home.
    struct Scratch {
        dir: PathBuf,
        root: PathBuf,
        projects: PathBuf,
    }

    impl Scratch {
        fn new(test: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rt-usage-scan-{test}-{}", uuid::Uuid::new_v4()));
            let root = dir.join("accounts");
            let projects = dir.join("claude").join("projects");
            std::fs::create_dir_all(projects.join("D--work-repo"))
                .expect("the projects folder can be made");
            Self {
                dir,
                root,
                projects,
            }
        }

        /// The transcript of conversation `conversation`.
        fn transcript(&self, conversation: &str) -> PathBuf {
            self.projects
                .join("D--work-repo")
                .join(format!("{conversation}.jsonl"))
        }

        fn scan(&self, now: Timestamp) -> UsageScan {
            scan(&self.site(&self.projects, now, &|| false)).expect("the scan runs")
        }

        fn site<'a>(
            &'a self,
            projects: &'a Path,
            now: Timestamp,
            stopping: &'a dyn Fn() -> bool,
        ) -> ScanSite<'a> {
            ScanSite {
                root: &self.root,
                projects,
                now,
                stopping,
            }
        }

        fn weights(&self) -> UsageWeights {
            read_weights(&self.root).expect("the weights read")
        }

        fn file(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }
    }

    /// An assistant line of message `id` at `stamp` with `usage`.
    fn line(id: &str, stamp: &str, model: &str, usage: &Value) -> String {
        let record = json!({
            "type": "assistant",
            "timestamp": stamp,
            "cwd": CWD,
            "sessionId": "ignored",
            "message": {"id": id, "model": model, "usage": usage},
        });
        format!("{record}\n")
    }

    /// An Opus line of message `id` at `stamp` worth `usd` in output tokens.
    fn opus(id: &str, stamp: &str, usd: f64) -> String {
        line(id, stamp, OPUS, &output(usd))
    }

    /// A usage of output tokens worth `usd` on Opus.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the test's dollar figures are small whole multiples of a token's price"
    )]
    fn output(usd: f64) -> Value {
        json!({"input_tokens": 0, "output_tokens": (usd * 50_000.0).round() as u64})
    }

    fn append(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("the transcript's folder can be made");
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("the transcript opens");
        file.write_all(text.as_bytes())
            .expect("the transcript is written");
    }

    /// The weight of (`CWD`, `conversation`) in `hour`; 0 when there is none.
    fn usd_at(weights: &UsageWeights, hour: &str, conversation: &str) -> f64 {
        weights
            .hours
            .get(hour)
            .into_iter()
            .flatten()
            .filter(|weight| weight.cwd == CWD && weight.conversation == conversation)
            .map(|weight| weight.usd)
            .sum()
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn file_json(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).expect("the file reads"))
            .expect("the file is JSON")
    }

    #[test]
    fn a_first_scan_counts_only_from_the_current_hour() {
        let scratch = Scratch::new("first");
        let path = scratch.transcript("conv-a");
        append(&path, &opus("m1", "2026-11-15T09:59:59Z", 1.0));
        append(&path, &opus("m2", "2026-11-15T10:05:00Z", 2.0));

        let read = scratch.scan(at(NOW));

        assert_eq!(read, UsageScan { lines: 2, files: 1 });
        let weights = scratch.weights();
        assert_eq!(weights.hours.len(), 1, "{weights:?}");
        assert_close(usd_at(&weights, HOUR, "conv-a"), 2.0);
        assert_eq!(file_json(&scratch.file(STATE_FILE))["since"], json!(HOUR));
    }

    #[test]
    fn an_assistant_line_is_weighed_by_list_price() {
        let scratch = Scratch::new("price");
        let usage = json!({
            "input_tokens": 1_000_000,
            "output_tokens": 100_000,
            "cache_read_input_tokens": 1_000_000,
            "cache_creation_input_tokens": 2_000_000,
            "cache_creation": {
                "ephemeral_5m_input_tokens": 1_000_000,
                "ephemeral_1h_input_tokens": 1_000_000,
            },
        });
        append(
            &scratch.transcript("conv-a"),
            &line("m1", "2026-11-15T10:01:00Z", OPUS, &usage),
        );
        let user = json!({"type": "user", "timestamp": "2026-11-15T10:01:00Z", "cwd": CWD,
            "message": {"id": "u1", "model": OPUS, "usage": output(5.0)}});
        append(&scratch.transcript("conv-a"), &format!("{user}\n"));

        scratch.scan(at(NOW));

        // $4 input + $2 output + $0.20 cache read + $5 5-minute write + $8 1-hour write.
        assert_close(usd_at(&scratch.weights(), HOUR, "conv-a"), 19.2);
    }

    #[test]
    fn a_streamed_message_counts_once_at_its_largest_usage() {
        let scratch = Scratch::new("streamed");
        let path = scratch.transcript("conv-a");
        append(&path, &opus("m1", "2026-11-15T10:01:00Z", 1.0));
        append(&path, &opus("m1", "2026-11-15T10:01:01Z", 3.0));
        append(&path, &opus("m1", "2026-11-15T10:01:02Z", 2.0));
        scratch.scan(at(NOW));
        append(&path, &opus("m1", "2026-11-15T10:01:03Z", 3.0));

        scratch.scan(at(NOW));

        assert_close(usd_at(&scratch.weights(), HOUR, "conv-a"), 3.0);
    }

    #[test]
    fn a_partial_last_line_waits_for_the_next_scan() {
        let scratch = Scratch::new("partial");
        let path = scratch.transcript("conv-a");
        append(&path, &opus("m1", "2026-11-15T10:01:00Z", 1.0));
        let second = opus("m2", "2026-11-15T10:02:00Z", 2.0);
        let (head, tail) = second.split_at(second.len() / 2);
        append(&path, head);

        let first = scratch.scan(at(NOW));
        assert_eq!(first, UsageScan { lines: 1, files: 1 });
        assert_close(usd_at(&scratch.weights(), HOUR, "conv-a"), 1.0);

        append(&path, tail);
        let next = scratch.scan(at(NOW));

        assert_eq!(next, UsageScan { lines: 1, files: 1 });
        assert_close(usd_at(&scratch.weights(), HOUR, "conv-a"), 3.0);
    }

    #[test]
    fn a_subagent_transcript_counts_under_its_parent() {
        let scratch = Scratch::new("subagent");
        append(
            &scratch.transcript("conv-a"),
            &opus("m1", "2026-11-15T10:01:00Z", 1.0),
        );
        let subagent = scratch
            .projects
            .join("D--work-repo")
            .join("conv-a")
            .join("subagents")
            .join("agent-x1.jsonl");
        append(&subagent, &opus("s1", "2026-11-15T10:02:00Z", 2.0));

        scratch.scan(at(NOW));

        let weights = scratch.weights();
        assert_close(usd_at(&weights, HOUR, "conv-a"), 3.0);
        assert_eq!(weights.hours[HOUR].len(), 1, "{weights:?}");
    }

    #[test]
    fn a_second_scan_reads_only_new_lines() {
        let scratch = Scratch::new("second");
        let path = scratch.transcript("conv-a");
        append(&path, &opus("m1", "2026-11-15T10:01:00Z", 1.0));
        append(
            &scratch.transcript("conv-b"),
            &opus("b1", "2026-11-15T10:01:00Z", 4.0),
        );
        scratch.scan(at(NOW));
        append(&path, &opus("m2", "2026-11-15T11:30:00Z", 2.0));

        let read = scratch.scan(at("2026-11-15T11:35:00Z"));

        assert_eq!(read, UsageScan { lines: 1, files: 1 });
        let weights = scratch.weights();
        assert_close(usd_at(&weights, HOUR, "conv-a"), 1.0);
        assert_close(usd_at(&weights, HOUR, "conv-b"), 4.0);
        assert_close(usd_at(&weights, "2026-11-15T11:00:00Z", "conv-a"), 2.0);
    }

    #[test]
    fn a_truncated_file_restarts_at_zero() {
        let scratch = Scratch::new("truncated");
        let path = scratch.transcript("conv-a");
        append(&path, &opus("m1", "2026-11-15T10:01:00Z", 1.0));
        append(&path, &opus("m2", "2026-11-15T10:02:00Z", 2.0));
        scratch.scan(at(NOW));

        std::fs::write(&path, opus("m3", "2026-11-15T10:03:00Z", 4.0))
            .expect("the transcript is replaced");
        let read = scratch.scan(at(NOW));

        assert_eq!(read, UsageScan { lines: 1, files: 1 });
        assert_close(usd_at(&scratch.weights(), HOUR, "conv-a"), 7.0);
    }

    #[test]
    fn an_unknown_model_is_skipped() {
        let scratch = Scratch::new("unknown");
        let path = scratch.transcript("conv-a");
        append(
            &path,
            &line("d1", "2026-11-15T10:01:00Z", "deepseek-chat", &output(1.0)),
        );
        append(&path, &opus("m1", "2026-11-15T10:02:00Z", 2.0));

        let read = scratch.scan(at(NOW));

        assert_eq!(read, UsageScan { lines: 2, files: 1 });
        assert_close(usd_at(&scratch.weights(), HOUR, "conv-a"), 2.0);
    }

    #[test]
    fn a_torn_pair_is_set_aside_and_restarts() {
        let scratch = Scratch::new("torn");
        let path = scratch.transcript("conv-a");
        append(&path, &opus("m1", "2026-11-15T10:01:00Z", 1.0));
        scratch.scan(at(NOW));
        let mut state = file_json(&scratch.file(STATE_FILE));
        state["generation"] = json!(99);
        std::fs::write(scratch.file(STATE_FILE), state.to_string()).expect("the state is torn");
        let torn_weights = std::fs::read(scratch.file(WEIGHTS_FILE)).expect("the weights read");
        let later = at(NOW) + SignedDuration::from_mins(5);

        scratch.scan(later);

        let secs = later.as_second();
        let aside = |stem: &str| scratch.file(&format!("{stem}.broken-{secs}.json"));
        assert_eq!(
            std::fs::read(aside("usage-weights")).expect("the weights were set aside"),
            torn_weights
        );
        assert_eq!(
            file_json(&aside("usage-weights-state"))["generation"],
            json!(99),
            "the state was set aside"
        );
        assert_close(usd_at(&scratch.weights(), HOUR, "conv-a"), 1.0);
        assert_eq!(
            file_json(&scratch.file(WEIGHTS_FILE))["generation"],
            file_json(&scratch.file(STATE_FILE))["generation"],
        );
    }

    #[test]
    fn hours_older_than_400_days_are_dropped() {
        let scratch = Scratch::new("prune");
        let path = scratch.transcript("conv-a");
        append(&path, &opus("m1", "2026-11-15T10:01:00Z", 1.0));
        scratch.scan(at(NOW));
        let old = (at(HOUR) - SignedDuration::from_hours(401 * 24)).to_string();
        let kept = (at(HOUR) - SignedDuration::from_hours(399 * 24)).to_string();
        let mut weights = file_json(&scratch.file(WEIGHTS_FILE));
        let entry = json!([{"cwd": CWD, "conversation": "conv-old", "usd": 1.0}]);
        weights["hours"][&old] = entry.clone();
        weights["hours"][&kept] = entry;
        std::fs::write(scratch.file(WEIGHTS_FILE), weights.to_string())
            .expect("the weights are seeded");
        append(&path, &opus("m2", "2026-11-15T10:02:00Z", 2.0));

        scratch.scan(at(NOW));

        let hours = scratch.weights().hours;
        assert!(!hours.contains_key(&old), "{hours:?}");
        assert!(hours.contains_key(&kept), "{hours:?}");
        assert!(hours.contains_key(HOUR), "{hours:?}");
    }

    #[test]
    fn a_scan_with_nothing_new_writes_nothing() {
        let scratch = Scratch::new("nothing_new");
        append(
            &scratch.transcript("conv-a"),
            &opus("m1", "2026-11-15T10:01:00Z", 1.0),
        );
        scratch.scan(at(NOW));
        // The same content in another layout: a write would put it back compact.
        let mut pretty = Vec::new();
        for name in [WEIGHTS_FILE, STATE_FILE] {
            let text = serde_json::to_string_pretty(&file_json(&scratch.file(name)))
                .expect("the file re-serializes");
            std::fs::write(scratch.file(name), &text).expect("the pretty copy is written");
            pretty.push(text);
        }

        let read = scratch.scan(at(NOW) + SignedDuration::from_mins(5));

        assert_eq!(read, UsageScan::default());
        for (name, text) in [WEIGHTS_FILE, STATE_FILE].into_iter().zip(pretty) {
            let now = std::fs::read_to_string(scratch.file(name)).expect("the file reads");
            assert_eq!(now, text, "{name}");
        }
    }

    #[test]
    fn usage_weights_reads_back_what_the_scan_wrote() {
        let scratch = Scratch::new("read_back");
        std::fs::write(scratch.dir.join("claude").join(".claude.json"), "{}")
            .expect("the agent's global config is written");
        // A minute ahead, so an hour that turns during the test still counts it.
        let stamp = Timestamp::now() + SignedDuration::from_mins(1);
        append(
            &scratch.transcript("conv-a"),
            &opus("m1", &stamp.to_string(), 2.0),
        );
        let mut cfg = AccountsConfig::new(scratch.root.clone());
        cfg.agent_home = Some(scratch.dir.join("claude"));
        let service = crate::accounts::ClaudeAccounts::new(cfg);

        let read = service.scan_usage().expect("the scan runs");
        let weights = service.usage_weights().expect("the weights read");

        assert_eq!(read, UsageScan { lines: 1, files: 1 });
        let start = stamp.as_second().div_euclid(3600) * 3600;
        let hour = Timestamp::from_second(start)
            .expect("the hour is a time")
            .to_string();
        assert_eq!(
            weights.hours.get(&hour),
            Some(&vec![UsageWeight {
                cwd: CWD.to_owned(),
                conversation: "conv-a".to_owned(),
                usd: 2.0,
            }]),
            "{weights:?}"
        );
    }

    #[test]
    fn a_folder_that_fails_to_list_for_one_scan_recounts_nothing() {
        let scratch = Scratch::new("unlisted");
        append(
            &scratch.transcript("conv-a"),
            &opus("m1", "2026-11-15T10:01:00Z", 1.0),
        );
        scratch.scan(at(NOW));

        // A walk that listed nothing, as when the projects folder fails to list.
        let unlisted = scan_found(&scratch.site(&scratch.projects, at(NOW), &|| false), &[])
            .expect("the scan runs");
        let next = scratch.scan(at(NOW));

        assert_eq!(unlisted, UsageScan::default());
        assert_eq!(next, UsageScan::default(), "nothing is read again");
        assert_close(usd_at(&scratch.weights(), HOUR, "conv-a"), 1.0);
    }

    #[test]
    fn offsets_are_keyed_relative_to_the_projects_folder() {
        let scratch = Scratch::new("respelled");
        append(
            &scratch.transcript("conv-a"),
            &opus("m1", "2026-11-15T10:01:00Z", 1.0),
        );
        scratch.scan(at(NOW));
        let respelled = scratch
            .dir
            .join("claude")
            .join("..")
            .join("claude")
            .join("projects");

        let read = scan(&scratch.site(&respelled, at(NOW), &|| false)).expect("the scan runs");

        assert_eq!(read, UsageScan::default());
        assert_close(usd_at(&scratch.weights(), HOUR, "conv-a"), 1.0);
        let state = file_json(&scratch.file(STATE_FILE));
        assert_eq!(
            state["offsets"]
                .as_object()
                .map(|offsets| offsets.keys().cloned().collect::<Vec<_>>()),
            Some(vec!["D--work-repo/conv-a.jsonl".to_owned()]),
            "{state}"
        );
    }

    #[test]
    fn a_scan_while_another_holds_the_lock_writes_nothing() {
        let scratch = Scratch::new("locked");
        std::fs::create_dir_all(&scratch.root).expect("the store root can be made");
        let _held =
            claude_accounts::FileLock::acquire(&scratch.file(LOCK_FILE), std::time::Duration::ZERO)
                .expect("the test holds the scan lock");
        append(
            &scratch.transcript("conv-a"),
            &opus("m1", "2026-11-15T10:01:00Z", 1.0),
        );

        let read = scratch.scan(at(NOW));

        assert_eq!(read, UsageScan::default());
        assert!(!scratch.file(WEIGHTS_FILE).exists(), "no weights written");
        assert!(!scratch.file(STATE_FILE).exists(), "no state written");
    }

    #[test]
    fn a_scan_after_shutdown_began_writes_nothing() {
        let scratch = Scratch::new("shutdown");
        std::fs::write(scratch.dir.join("claude").join(".claude.json"), "{}")
            .expect("the agent's global config is written");
        let stamp = Timestamp::now() + SignedDuration::from_mins(1);
        append(
            &scratch.transcript("conv-a"),
            &opus("m1", &stamp.to_string(), 2.0),
        );
        let mut cfg = AccountsConfig::new(scratch.root.clone());
        cfg.agent_home = Some(scratch.dir.join("claude"));
        let service = crate::accounts::ClaudeAccounts::new(cfg);
        service.begin_shutdown(std::time::Duration::ZERO);

        let read = service.scan_usage().expect("the scan runs");

        assert_eq!(read, UsageScan::default());
        assert!(!scratch.file(WEIGHTS_FILE).exists(), "no weights written");
        assert!(!scratch.file(STATE_FILE).exists(), "no state written");
    }
}
