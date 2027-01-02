//! The updater's core: finds a newer published release on the GitHub Releases
//! feed, downloads its installer into a fresh folder, and verifies it against
//! the release's `.sha256` asset while holding the file open so nothing can
//! replace it (`docs/auto-update.md`, decisions 1, 2 and 4). No UI lives
//! here: the client calls [`check_and_download`] from a background task.

use anyhow::{Context as _, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use tracing::{info, warn};

pub mod macos_stage;

/// The release feed's base URL when [`FEED_BASE_VAR`] is unset.
pub const DEFAULT_FEED_BASE: &str = "https://api.github.com";
/// The variable that points the release feed at another base URL.
pub const FEED_BASE_VAR: &str = "RUSTLING_TULIP_UPDATE_FEED";
/// What a download whose SHA-256 differs from its release's fails with.
pub const HASH_MISMATCH: &str = "the download's SHA-256 does not match its release";

/// The feed's path below its base URL: 100 releases a page, so a changelog
/// covering a long gap between updates reaches every release.
const FEED_PATH: &str = "/repos/leftos/rustling-tulip/releases?per_page=100";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A bound on how long the feed or a download may go without receiving a byte.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// A bound on the changelog's one feed request, which a reader waits on in
/// the What's new window.
const CHANGELOG_TIMEOUT: Duration = Duration::from_secs(30);

/// A release newer than the running client that the feed offers, with both
/// its assets' download URLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The release's version, from its `v<version>` tag.
    pub version: semver::Version,
    /// Where the update's asset for this platform downloads from.
    pub installer_url: String,
    /// Where the update asset's `.sha256` downloads from.
    pub sha256_url: String,
    /// The update's asset for this platform, as [`asset_name`] names it.
    pub installer_name: String,
    /// The changelog from the running version up to this one, as
    /// [`changelog_text`] joins it; empty until `pick` fills it from the
    /// feed's other releases.
    pub notes: String,
}

/// A downloaded installer whose SHA-256 matched its release. On Windows
/// `file` is held open with write and delete sharing denied, so the verified
/// file cannot be replaced for as long as this lives; on macOS the zip is only
/// read by `ditto`, and nothing holds it.
#[derive(Debug)]
pub struct Ready {
    /// The release's version.
    pub version: semver::Version,
    /// The installer, in its own `updates/<version>-<random>/` folder.
    pub path: PathBuf,
    /// The handle the hash was read through.
    pub file: File,
    /// The changelog from the version the update was offered over, as
    /// [`changelog_text`] joins it.
    pub notes: String,
}

/// One release in the feed; only the fields the pick and the changelog read.
#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The release feed's base URL: [`FEED_BASE_VAR`] when set and non-empty,
/// else [`DEFAULT_FEED_BASE`].
#[must_use]
pub fn feed_base() -> String {
    match std::env::var(FEED_BASE_VAR) {
        Ok(value) if !value.is_empty() => value,
        _ => DEFAULT_FEED_BASE.to_owned(),
    }
}

/// Whether this build checks the feed: a build without debug assertions
/// always does, a dev build only with [`FEED_BASE_VAR`] set.
#[must_use]
pub fn checks_allowed() -> bool {
    !cfg!(debug_assertions) || std::env::var_os(FEED_BASE_VAR).is_some_and(|v| !v.is_empty())
}

/// A platform the release feed publishes update assets for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Windows: the NSIS setup exe.
    Windows,
    /// macOS on Apple silicon: a zip of the `.app`.
    MacArm64,
}

impl Platform {
    /// The platform this client runs on; `None` where the feed publishes no
    /// update asset for it.
    #[must_use]
    pub fn current() -> Option<Self> {
        #[cfg(windows)]
        {
            Some(Self::Windows)
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Some(Self::MacArm64)
        }
        #[cfg(not(any(windows, all(target_os = "macos", target_arch = "aarch64"))))]
        {
            None
        }
    }
}

/// The update asset `raw_version` carries on `platform`: the setup exe on
/// Windows, the `.app` zip on Apple-silicon macOS. Its `.sha256` asset is
/// this name with `.sha256` appended.
#[must_use]
pub fn asset_name(raw_version: &str, platform: Platform) -> String {
    let suffix = match platform {
        Platform::Windows => "setup.exe",
        Platform::MacArm64 => "macos-arm64.zip",
    };
    format!("rustling-tulip-{raw_version}-{suffix}")
}

/// The newest non-draft release in the feed `json` strictly newer than
/// `current` by semver, pre-releases included, that carries both this
/// platform's update asset and its `.sha256`. A release whose tag is not
/// `v<version>` is skipped; a feed that does not decode is logged and offers
/// nothing, and so does a platform the feed publishes no asset for.
#[must_use]
pub fn parse_releases(json: &str, current: &semver::Version) -> Option<Offer> {
    let platform = this_platform()?;
    parse_releases_for(json, current, platform)
}

/// [`parse_releases`] for `platform`: the newest release carrying both that
/// platform's update asset and the asset's `.sha256`.
#[must_use]
pub fn parse_releases_for(
    json: &str,
    current: &semver::Version,
    platform: Platform,
) -> Option<Offer> {
    match decode_releases(json) {
        Ok(releases) => pick(&releases, current, platform),
        Err(err) => {
            warn!("update: {err:#}");
            None
        }
    }
}

/// [`Platform::current`], logging when this platform has no update asset.
fn this_platform() -> Option<Platform> {
    let platform = Platform::current();
    if platform.is_none() {
        tracing::debug!("update: no release asset for this platform");
    }
    platform
}

fn decode_releases(json: &str) -> anyhow::Result<Vec<Release>> {
    serde_json::from_str(json).context("the release feed did not decode")
}

/// See [`parse_releases`].
fn pick(releases: &[Release], current: &semver::Version, platform: Platform) -> Option<Offer> {
    let mut offer = releases
        .iter()
        .filter(|release| !release.draft)
        .filter_map(|release| offer_of(release, platform))
        .filter(|offer| offer.version > *current)
        .max_by(|a, b| a.version.cmp(&b.version))?;
    offer.notes = changelog_text(&notes_between(releases, Some(current), &offer.version));
    Some(offer)
}

/// The offer `release` makes on `platform`: its tag `v<version>` parsed, and
/// both assets found by name.
fn offer_of(release: &Release, platform: Platform) -> Option<Offer> {
    let raw = release.tag_name.strip_prefix('v')?;
    let version = semver::Version::parse(raw).ok()?;
    let installer_name = asset_name(raw, platform);
    let sha256_name = format!("{installer_name}.sha256");
    let url_of = |name: &str| {
        release
            .assets
            .iter()
            .find(|asset| asset.name == name)
            .map(|asset| asset.browser_download_url.clone())
    };
    Some(Offer {
        version,
        installer_url: url_of(&installer_name)?,
        sha256_url: url_of(&sha256_name)?,
        installer_name,
        notes: String::new(),
    })
}

/// What an update to a release breaks, as the marker lines in its notes
/// say (`docs/release.md`, "Mark what a release breaks").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Breaks {
    /// The update ends the live sessions on the machine it updates.
    pub sessions: bool,
    /// The release no longer speaks a protocol version the one before it did.
    pub protocol: bool,
}

impl Breaks {
    /// Whether the update breaks anything.
    #[must_use]
    pub fn any(self) -> bool {
        self.sessions || self.protocol
    }

    /// What either breaks.
    fn or(self, other: Self) -> Self {
        Self {
            sessions: self.sessions || other.sessions,
            protocol: self.protocol || other.protocol,
        }
    }
}

/// The newest release after a version, and what the releases after that
/// version up to it break together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreaksOffer {
    /// The newest release's version.
    pub newest: semver::Version,
    /// What any release in the range breaks.
    pub breaks: Breaks,
}

/// The words of a marker line, `<!-- breaks: sessions, protocol -->` with
/// any spacing and `breaks` in any case, trimmed and lower-cased; `None` for
/// any other line.
fn marker_words(line: &str) -> Option<Vec<String>> {
    let inner = line.trim().strip_prefix("<!--")?.strip_suffix("-->")?;
    let (key, words) = inner.split_once(':')?;
    if !key.trim().eq_ignore_ascii_case("breaks") {
        return None;
    }
    Some(
        words
            .split(',')
            .map(|word| word.trim().to_lowercase())
            .collect(),
    )
}

/// What the marker lines in the release notes `body` say the release
/// breaks: `sessions` and `protocol` count, any other word is ignored, and
/// notes without a marker break nothing.
#[must_use]
pub fn breaks_of(body: &str) -> Breaks {
    body.lines()
        .filter_map(marker_words)
        .flatten()
        .fold(Breaks::default(), |breaks, word| match word.as_str() {
            "sessions" => Breaks {
                sessions: true,
                ..breaks
            },
            "protocol" => Breaks {
                protocol: true,
                ..breaks
            },
            _ => breaks,
        })
}

/// One release's notes, from its feed body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNotes {
    /// The release's version, from its `v<version>` tag.
    pub version: semver::Version,
    /// The release's notes, with `\r\n` turned into `\n` and trimmed.
    pub body: String,
}

impl ReleaseNotes {
    /// The notes `release` carries: its tag parsed as `v<version>` and its
    /// body normalized, without the marker lines [`breaks_of`] reads; `None`
    /// when the tag is not `v<version>` or the body is empty.
    fn of(release: &Release) -> Option<Self> {
        let version = semver::Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
        let body = release
            .body
            .as_deref()?
            .lines()
            .filter(|line| marker_words(line).is_none())
            .collect::<Vec<_>>()
            .join("\n");
        let body = body.trim().to_owned();
        if body.is_empty() {
            return None;
        }
        Some(Self { version, body })
    }
}

/// The notes of every release in `releases` in range, newest first: newer
/// than `after` and no newer than `through`, or `through` alone when `after`
/// is unknown. A draft, a tag that is not `v<version>` and a release without
/// notes are left out.
fn notes_between(
    releases: &[Release],
    after: Option<&semver::Version>,
    through: &semver::Version,
) -> Vec<ReleaseNotes> {
    let in_range = |version: &semver::Version| match after {
        Some(after) => version > after && version <= through,
        None => version == through,
    };
    let mut notes: Vec<ReleaseNotes> = releases
        .iter()
        .filter(|release| !release.draft)
        .filter_map(ReleaseNotes::of)
        .filter(|notes| in_range(&notes.version))
        .collect();
    notes.sort_by_key(|notes| std::cmp::Reverse(notes.version.clone()));
    notes
}

/// The changelog `notes` join to, newest first: for each release its
/// `## v<version>` heading, a blank line and its body, releases separated by
/// one blank line, with no trailing newline. No notes is the empty string.
#[must_use]
pub fn changelog_text(notes: &[ReleaseNotes]) -> String {
    notes
        .iter()
        .map(|notes| format!("## v{}\n\n{}", notes.version, notes.body))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The changelog from the feed `json`: every release after `after` and up to
/// `through`, as [`changelog_text`] joins them. The pure entry the tests use;
/// [`parse_releases`] logs a feed that does not decode, this returns it.
///
/// # Errors
///
/// Fails when the feed does not decode.
pub fn parse_changelog(
    json: &str,
    after: Option<&semver::Version>,
    through: &semver::Version,
) -> anyhow::Result<String> {
    let releases = decode_releases(json)?;
    Ok(changelog_text(&notes_between(&releases, after, through)))
}

/// The newest non-draft release in `releases` newer than `from`, assets or
/// not, and what every non-draft release newer than `from` breaks; `None`
/// when nothing is newer.
fn breaks_in(releases: &[Release], from: &semver::Version) -> Option<BreaksOffer> {
    let newer: Vec<(semver::Version, Breaks)> = releases
        .iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let version = semver::Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
            (version > *from).then(|| (version, breaks_of(release.body.as_deref().unwrap_or(""))))
        })
        .collect();
    let newest = newer.iter().map(|(version, _)| version).max()?.clone();
    let breaks = newer
        .iter()
        .fold(Breaks::default(), |all, (_, breaks)| all.or(*breaks));
    Some(BreaksOffer { newest, breaks })
}

/// The newest release the feed `json` lists, as [`newest_release`] reads it:
/// the newest non-draft release whose tag is `v<semver>`, pre-releases and
/// releases without assets included; `None` when there is none.
///
/// # Errors
///
/// Fails when the feed does not decode.
pub fn parse_newest_release(json: &str) -> anyhow::Result<Option<semver::Version>> {
    Ok(newest_in(&decode_releases(json)?))
}

/// The newest non-draft release in `releases` whose tag is `v<semver>`,
/// assets or not.
fn newest_in(releases: &[Release]) -> Option<semver::Version> {
    releases
        .iter()
        .filter(|release| !release.draft)
        .filter_map(|release| semver::Version::parse(release.tag_name.strip_prefix('v')?).ok())
        .max()
}

/// Fetches the feed at `feed_base` once and returns the newest release it
/// lists, as [`parse_newest_release`] picks it, whatever this platform. The
/// request runs on a thread of its own with a current-thread runtime; this
/// blocks until it finishes, so call it from a background task.
///
/// # Errors
///
/// Fails when the feed cannot be fetched or decoded.
pub fn newest_release(feed_base: &str) -> anyhow::Result<Option<semver::Version>> {
    let feed_base = feed_base.to_owned();
    let worker = std::thread::Builder::new()
        .name("update-newest".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("building the update thread's runtime")?;
            runtime.block_on(async {
                let http = http_client_within(&semver::Version::new(0, 0, 0), CHANGELOG_TIMEOUT)?;
                let body = fetch_feed(&http, &feed_base).await?;
                parse_newest_release(&body)
            })
        })
        .context("spawning the update thread")?;
    worker
        .join()
        .map_err(|_| anyhow!("the update thread panicked"))?
}

/// What the releases in the feed `json` after `from` break, and the newest
/// of them, as [`breaks_since`] reads it; `None` when nothing is newer.
///
/// # Errors
///
/// Fails when the feed does not decode.
pub fn parse_breaks_since(
    json: &str,
    from: &semver::Version,
) -> anyhow::Result<Option<BreaksOffer>> {
    Ok(breaks_in(&decode_releases(json)?, from))
}

/// Fetches the feed at `feed_base` once and returns the newest release after
/// `from` and what the releases after `from` up to it break together;
/// `None` when nothing is newer. The request runs on a thread of its own
/// with a current-thread runtime; this blocks until it finishes, so call it
/// from a background task.
///
/// # Errors
///
/// Fails when the feed cannot be fetched or decoded.
pub fn breaks_since(
    from: &semver::Version,
    feed_base: &str,
) -> anyhow::Result<Option<BreaksOffer>> {
    let (from, feed_base) = (from.clone(), feed_base.to_owned());
    let worker = std::thread::Builder::new()
        .name("update-breaks".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("building the update thread's runtime")?;
            runtime.block_on(async {
                let http = http_client_within(&from, CHANGELOG_TIMEOUT)?;
                let body = fetch_feed(&http, &feed_base).await?;
                parse_breaks_since(&body, &from)
            })
        })
        .context("spawning the update thread")?;
    worker
        .join()
        .map_err(|_| anyhow!("the update thread panicked"))?
}

/// The SHA-256 a release's `.sha256` asset holds: exactly
/// `<64 hex>  <expected_name>`, with optional trailing whitespace or newline.
///
/// # Errors
///
/// Fails when the text is not that shape, names another file, or its hash is
/// not 64 hex digits.
pub fn parse_sha256(text: &str, expected_name: &str) -> anyhow::Result<[u8; 32]> {
    let line = text.trim_end();
    let (hex, name) = line
        .split_once("  ")
        .ok_or_else(|| anyhow!("the .sha256 file is not `<hash>  <name>`: {line:?}"))?;
    if name != expected_name {
        bail!("the .sha256 file names {name:?}, not {expected_name:?}");
    }
    decode_hex(hex)
}

/// `hex` as 32 bytes, refusing anything but 64 hex digits.
fn decode_hex(hex: &str) -> anyhow::Result<[u8; 32]> {
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).and_then(|digit| u8::try_from(digit).ok()))
        .collect::<Option<_>>()
        .ok_or_else(|| anyhow!("the .sha256 hash is not hex: {hex:?}"))?;
    if digits.len() != 64 {
        bail!("the .sha256 hash has {} hex digits, not 64", digits.len());
    }
    let mut bytes = [0_u8; 32];
    let (pairs, _) = digits.as_chunks::<2>();
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        *byte = high * 16 + low;
    }
    Ok(bytes)
}

/// Checks the feed at `feed_base` for a release newer than `current` and, when
/// there is one, downloads and verifies it into a fresh folder under
/// `updates_root`. The network calls run on a thread of their own with a
/// current-thread runtime; this blocks until they finish, so call it from a
/// background task.
///
/// # Errors
///
/// Fails when the feed cannot be fetched or decoded, a download fails, or the
/// download's SHA-256 does not match its release ([`HASH_MISMATCH`]); a
/// failed download's folder is deleted.
pub fn check_and_download(
    current: &semver::Version,
    updates_root: &Path,
    feed_base: &str,
) -> anyhow::Result<Option<Ready>> {
    let (current, updates_root, feed_base) = (
        current.clone(),
        updates_root.to_path_buf(),
        feed_base.to_owned(),
    );
    let worker = std::thread::Builder::new()
        .name("update".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("building the update thread's runtime")?;
            runtime.block_on(Box::pin(check_then_download(
                &current,
                &updates_root,
                &feed_base,
            )))
        })
        .context("spawning the update thread")?;
    worker
        .join()
        .map_err(|_| anyhow!("the update thread panicked"))?
}

async fn check_then_download(
    current: &semver::Version,
    updates_root: &Path,
    feed_base: &str,
) -> anyhow::Result<Option<Ready>> {
    let http = http_client(current)?;
    let Some(offer) = fetch_offer(&http, current, feed_base).await? else {
        info!(%current, "update: no newer release");
        return Ok(None);
    };
    info!(version = %offer.version, "update: downloading release");
    download(&http, &offer, updates_root).await.map(Some)
}

fn http_client(current: &semver::Version) -> anyhow::Result<reqwest::Client> {
    stalling_client(current, STALL_TIMEOUT)
}

/// The TLS client config every update HTTP client uses, once a caller set
/// one; unset, reqwest builds its own from the OS's root certificates.
static FEED_TLS: OnceLock<rustls::ClientConfig> = OnceLock::new();

/// Makes every update HTTP client built from now on use `config` for TLS:
/// a platform whose roots are not certificate files (iOS) hands in its
/// platform verifier's. The first call wins; a later one is logged and
/// ignored.
pub fn set_tls_config(config: rustls::ClientConfig) {
    if FEED_TLS.set(config).is_err() {
        tracing::debug!("update: the feed's TLS config was already set; keeping the first");
    }
}

/// `builder` on the config [`set_tls_config`] set, if any.
fn with_feed_tls(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    match FEED_TLS.get() {
        Some(config) => builder.use_preconfigured_tls(config.clone()),
        None => builder,
    }
}

/// The update HTTP client: connecting is bounded, and so is each wait for the
/// next bytes, but not the whole transfer.
fn stalling_client(current: &semver::Version, stall: Duration) -> anyhow::Result<reqwest::Client> {
    with_feed_tls(reqwest::Client::builder())
        .user_agent(format!("rustling-tulip/{current}"))
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(stall)
        .build()
        .context("building the update HTTP client")
}

/// The changelog HTTP client, each whole request bounded by `timeout`.
fn http_client_within(
    current: &semver::Version,
    timeout: Duration,
) -> anyhow::Result<reqwest::Client> {
    with_feed_tls(reqwest::Client::builder())
        .user_agent(format!("rustling-tulip/{current}"))
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(timeout)
        .build()
        .context("building the update HTTP client")
}

async fn fetch_offer(
    http: &reqwest::Client,
    current: &semver::Version,
    feed_base: &str,
) -> anyhow::Result<Option<Offer>> {
    let Some(platform) = this_platform() else {
        return Ok(None);
    };
    let body = fetch_feed(http, feed_base).await?;
    Ok(pick(&decode_releases(&body)?, current, platform))
}

/// The feed's body from `feed_base`.
async fn fetch_feed(http: &reqwest::Client, feed_base: &str) -> anyhow::Result<String> {
    let url = format!("{}{FEED_PATH}", feed_base.trim_end_matches('/'));
    http.get(&url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("fetching the release feed {url}"))?
        .text()
        .await
        .with_context(|| format!("reading the release feed {url}"))
}

/// Fetches the feed at `feed_base` and returns the changelog for the releases
/// after `after` and up to `through`, as [`changelog_text`] joins them. The
/// request runs on a thread of its own with a current-thread runtime; this
/// blocks until it finishes, so call it from a background task.
///
/// # Errors
///
/// Fails when the feed cannot be fetched or decoded.
pub fn fetch_changelog(
    after: Option<&semver::Version>,
    through: &semver::Version,
    feed_base: &str,
) -> anyhow::Result<String> {
    let (after, through, feed_base) = (after.cloned(), through.clone(), feed_base.to_owned());
    let worker = std::thread::Builder::new()
        .name("update-changelog".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("building the update thread's runtime")?;
            runtime.block_on(async {
                let http = http_client_within(&through, CHANGELOG_TIMEOUT)?;
                let body = fetch_feed(&http, &feed_base).await?;
                parse_changelog(&body, after.as_ref(), &through)
            })
        })
        .context("spawning the update thread")?;
    worker
        .join()
        .map_err(|_| anyhow!("the update thread panicked"))?
}

/// Downloads `offer` into a fresh `updates_root/<version>-<8 random hex>`
/// folder: the `.sha256` first, then the installer, which is verified through
/// a held handle. Any failure deletes the folder.
async fn download(
    http: &reqwest::Client,
    offer: &Offer,
    updates_root: &Path,
) -> anyhow::Result<Ready> {
    let folder = fresh_folder(updates_root, &offer.version)?;
    let fetched = fetch_and_verify(http, offer, &folder).await;
    if fetched.is_err()
        && let Err(err) = std::fs::remove_dir_all(&folder)
    {
        warn!(folder = %folder.display(), "update: could not delete a failed download: {err}");
    }
    fetched
}

fn fresh_folder(updates_root: &Path, version: &semver::Version) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(updates_root)
        .with_context(|| format!("creating {}", updates_root.display()))?;
    let random: String = uuid::Uuid::new_v4()
        .simple()
        .to_string()
        .chars()
        .take(8)
        .collect();
    let folder = updates_root.join(format!("{version}-{random}"));
    std::fs::create_dir(&folder).with_context(|| format!("creating {}", folder.display()))?;
    Ok(folder)
}

async fn fetch_and_verify(
    http: &reqwest::Client,
    offer: &Offer,
    folder: &Path,
) -> anyhow::Result<Ready> {
    let sha256_text = get(http, &offer.sha256_url)
        .await?
        .text()
        .await
        .with_context(|| format!("reading {}", offer.sha256_url))?;
    let expected = parse_sha256(&sha256_text, &offer.installer_name)?;
    let path = folder.join(&offer.installer_name);
    fetch_to_file(http, &offer.installer_url, &path).await?;
    let mut file =
        open_held(&path).with_context(|| format!("opening {} to verify it", path.display()))?;
    let actual = sha256_of(&mut file).with_context(|| format!("hashing {}", path.display()))?;
    if actual != expected {
        warn!(version = %offer.version, "update: the download's SHA-256 does not match its release; discarded");
        bail!("{HASH_MISMATCH}");
    }
    info!(version = %offer.version, path = %path.display(), "update: release downloaded and verified");
    Ok(Ready {
        version: offer.version.clone(),
        path,
        file,
        notes: offer.notes.clone(),
    })
}

async fn get(http: &reqwest::Client, url: &str) -> anyhow::Result<reqwest::Response> {
    http.get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("fetching {url}"))
}

/// Streams `url` into a new file at `path`, closed when this returns.
async fn fetch_to_file(http: &reqwest::Client, url: &str, path: &Path) -> anyhow::Result<()> {
    let mut response = get(http, url).await?;
    let mut file = tokio::fs::File::create(path)
        .await
        .with_context(|| format!("creating {}", path.display()))?;
    while let Some(chunk) = response
        .chunk()
        .await
        .with_context(|| format!("downloading {url}"))?
    {
        file.write_all(&chunk)
            .await
            .with_context(|| format!("writing {}", path.display()))?;
    }
    file.flush()
        .await
        .with_context(|| format!("writing {}", path.display()))?;
    drop(file.into_std().await);
    Ok(())
}

/// Opens `path` for reading with write and delete sharing denied (Windows),
/// so nothing can write, rename over or delete it while the handle lives.
fn open_held(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.share_mode(windows::Win32::Storage::FileSystem::FILE_SHARE_READ.0);
    }
    options.open(path)
}

fn sha256_of(file: &mut File) -> std::io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hasher.finalize().into());
        }
        hasher.update(&buffer[..read]);
    }
}

/// Deletes every folder under `updates_root` but `keep` (a download folder,
/// such as a [`Ready`]'s), leaving files such as `last-result.json` alone.
/// Each failure is logged at warn; a missing `updates_root` has nothing to
/// delete.
pub fn clean_old(updates_root: &Path, keep: Option<&Path>) {
    let entries = match std::fs::read_dir(updates_root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        Err(err) => {
            warn!(root = %updates_root.display(), "update: could not list old downloads: {err}");
            return;
        }
    };
    for entry in entries {
        let path = match entry {
            Ok(entry) => entry.path(),
            Err(err) => {
                warn!(root = %updates_root.display(), "update: could not read an old download: {err}");
                continue;
            }
        };
        if !path.is_dir() || keep.is_some_and(|keep| keep == path) {
            continue;
        }
        if let Err(err) = std::fs::remove_dir_all(&path) {
            warn!(folder = %path.display(), "update: could not delete an old download: {err}");
        }
    }
}

/// The named mutex an update holds while it starts or applies, across every
/// Windows session; the installer's `apply-update` takes the same one.
pub const UPDATE_MUTEX: &str = r"Global\rustling-tulip-update";

/// The named mutex an installer run holds from before it clears its staging
/// folder until its `apply-update` returns, so one installer runs at a time;
/// the installer script (`tools/installer/rustling-tulip.nsi`) takes it.
pub const INSTALLER_MUTEX: &str = r"Local\rustling-tulip-installer";

/// The named manual-reset event a running client waits on, which the
/// installer script (`tools/installer/rustling-tulip.nsi`) sets to ask it to
/// quit for the update.
pub const QUIT_FOR_UPDATE_EVENT: &str = r"Local\rustling-tulip-quit-for-update";

/// The outcome `apply-update` recorded in `updates/last-result.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LastResult {
    /// The version replaced; `None` on a first install.
    #[serde(default)]
    pub from: Option<String>,
    /// The version the update installs.
    pub to: String,
    /// Whether the update is in place.
    pub ok: bool,
    /// The line that says what happened.
    pub message: String,
}

/// Reads `path` as a [`LastResult`] and deletes it; a missing file is
/// `None`, and any other failure is logged at warn.
#[must_use]
pub fn take_last_result(path: &Path) -> Option<LastResult> {
    let bytes = read_last_result_bytes(path)?;
    if let Err(err) = std::fs::remove_file(path) {
        warn!(path = %path.display(), "update: could not delete the last result: {err}");
    }
    decode_last_result(path, &bytes)
}

/// Reads `path` as a [`LastResult`] and leaves the file in place; a missing
/// file is `None`, and any other failure is logged at warn.
#[must_use]
pub fn read_last_result(path: &Path) -> Option<LastResult> {
    let bytes = read_last_result_bytes(path)?;
    decode_last_result(path, &bytes)
}

/// The bytes of `path`; a missing file is `None`, and any other read
/// failure is logged at warn.
fn read_last_result_bytes(path: &Path) -> Option<Vec<u8>> {
    match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            warn!(path = %path.display(), "update: could not read the last result: {err}");
            None
        }
    }
}

/// `bytes`, read from `path`, as a [`LastResult`]; a decode failure is
/// logged at warn.
fn decode_last_result(path: &Path, bytes: &[u8]) -> Option<LastResult> {
    match serde_json::from_slice(bytes) {
        Ok(result) => Some(result),
        Err(err) => {
            warn!(path = %path.display(), "update: the last result did not decode: {err}");
            None
        }
    }
}

/// Starts `program` with no console and no std handles, breaking away from
/// this process's job when the job allows it, as `apply-update`'s relaunch
/// does.
#[cfg(any(windows, target_os = "macos"))]
pub fn launch_detached(program: &Path, args: &[std::ffi::OsString]) -> anyhow::Result<()> {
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
                warn!("update: the job forbids breakaway; starting the installer inside it");
                command.creation_flags(DETACHED_PROCESS);
            }
            Err(err) => {
                return Err(err).with_context(|| format!("starting {}", program.display()));
            }
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Its own process group, so an interrupt or a hang-up in the terminal
        // that started the client does not reach the update it started.
        command.process_group(0);
    }
    command
        .spawn()
        .with_context(|| format!("starting {}", program.display()))?;
    Ok(())
}

/// Holds the update lock until dropped: a named Windows mutex owned without
/// waiting, which another update or the installer's `apply-update` cannot take
/// meanwhile.
pub type Hold = Box<dyn std::any::Any>;

/// Whether a `CreateMutexW` attempt leaves the update lock held by this
/// process or by another.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutexOutcome {
    /// The caller created the mutex and no other process owns it.
    Acquired,
    /// Another process holds the mutex.
    Held,
}

/// Maps `CreateMutexW`'s result and last error to whether this process can
/// hold the mutex: a fresh mutex is ours, an existing one or one another
/// account created (`ERROR_ACCESS_DENIED`) is held, and any other failure is
/// the Windows error code.
///
/// # Errors
///
/// Returns the Windows error code when `CreateMutexW` failed for any reason
/// other than another account's mutex.
#[cfg(any(windows, test))]
pub fn mutex_outcome(created: Result<(), u32>, last_error: u32) -> Result<MutexOutcome, u32> {
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    match created {
        Ok(()) if last_error == ERROR_ALREADY_EXISTS => Ok(MutexOutcome::Held),
        Ok(()) => Ok(MutexOutcome::Acquired),
        Err(code) if code == ERROR_ACCESS_DENIED => Ok(MutexOutcome::Held),
        Err(code) => Err(code),
    }
}

/// Takes the mutex `name` without waiting; `Ok(None)` when another process
/// holds it.
///
/// # Errors
///
/// Fails when the mutex cannot be created, or waiting on it fails.
#[cfg(windows)]
pub fn try_lock(name: &str) -> anyhow::Result<Option<Hold>> {
    use windows::Win32::Foundation::{
        GetLastError, SetLastError, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR,
    };
    use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
    use windows::core::PCWSTR;

    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: clearing the calling thread's last-error code so the mutex
    // creation's own code can be read.
    unsafe { SetLastError(WIN32_ERROR(0)) };
    // SAFETY: `wide` is NUL-terminated UTF-16 that outlives the call.
    let created = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) };
    // SAFETY: reading the calling thread's last-error code right after
    // `CreateMutexW`.
    let last_error = unsafe { GetLastError() }.0;
    let (outcome, handle) = match created {
        Ok(raw) => (mutex_outcome(Ok(()), last_error), Some(MutexHandle(raw))),
        Err(_) => (mutex_outcome(Err(last_error), last_error), None),
    };
    match outcome {
        Ok(MutexOutcome::Held) => return Ok(None),
        Err(code) => anyhow::bail!("creating the mutex {name} failed with error {code}"),
        Ok(MutexOutcome::Acquired) => {}
    }
    let Some(handle) = handle else {
        anyhow::bail!("creating the mutex {name} returned no handle");
    };
    // SAFETY: `handle.0` is the live mutex handle just created.
    let waited = unsafe { WaitForSingleObject(handle.0, 0) };
    if waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED {
        Ok(Some(Box::new(OwnedMutex(handle))))
    } else if waited == WAIT_TIMEOUT {
        Ok(None)
    } else {
        anyhow::bail!("waiting on the mutex {name} returned {}", waited.0)
    }
}

/// No cross-process update lock off Windows: one client quits as soon as it
/// starts an update, so a single client never presses twice, and two clients
/// updating at once are not excluded.
#[cfg(not(windows))]
pub fn try_lock(_name: &str) -> anyhow::Result<Option<Hold>> {
    Ok(Some(Box::new(())))
}

/// A mutex handle, closed on drop.
#[cfg(windows)]
struct MutexHandle(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for MutexHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from `CreateMutexW`, and this value owns
        // it alone and closes it once.
        if let Err(err) = unsafe { windows::Win32::Foundation::CloseHandle(self.0) } {
            tracing::warn!("update: closing the update mutex: {err}");
        }
    }
}

/// A mutex this thread owns, released on drop before its handle closes.
#[cfg(windows)]
struct OwnedMutex(MutexHandle);

#[cfg(windows)]
impl Drop for OwnedMutex {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex behind the live handle.
        if let Err(err) = unsafe { windows::Win32::System::Threading::ReleaseMutex(self.0.0) } {
            tracing::warn!("update: releasing the update mutex: {err}");
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::{
        Breaks, BreaksOffer, FEED_PATH, HASH_MISMATCH, LastResult, MutexOutcome, Offer, Platform,
        Ready, UPDATE_MUTEX, asset_name, breaks_of, breaks_since, check_and_download, download,
        fetch_changelog, http_client_within, mutex_outcome, newest_release, parse_changelog,
        parse_releases_for, parse_sha256, read_last_result, set_tls_config, stalling_client,
        take_last_result,
    };
    use serde_json::{Value, json};
    use sha2::{Digest as _, Sha256};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    /// Only a hang guard: no test asserts how long anything took.
    const HANG_GUARD: Duration = Duration::from_secs(60);
    const BASE: &str = "https://example.test";
    const INSTALLER: &[u8] = b"stand-in installer bytes";

    /// The update asset this platform's feed carries for `tag`.
    fn current_asset(tag: &str) -> String {
        asset_name(
            tag.trim_start_matches('v'),
            Platform::current().unwrap_or(Platform::Windows),
        )
    }

    /// The asset name the download tests serve and expect.
    fn name() -> String {
        current_asset("v0.6.0")
    }

    fn v(text: &str) -> semver::Version {
        semver::Version::parse(text).expect("a semver version")
    }

    /// A release tagged `tag` carrying the assets `names`, served under `base`.
    fn release(tag: &str, names: &[String], base: &str) -> Value {
        let assets: Vec<Value> = names
            .iter()
            .map(|name| json!({"name": name, "browser_download_url": format!("{base}/dl/{name}")}))
            .collect();
        json!({"tag_name": tag, "draft": false, "prerelease": true, "assets": assets})
    }

    fn installer_name(tag: &str) -> String {
        format!("rustling-tulip-{}-setup.exe", tag.trim_start_matches('v'))
    }

    /// A release tagged `tag` with both its assets.
    fn complete(tag: &str, base: &str) -> Value {
        let name = installer_name(tag);
        release(tag, &[format!("{name}.sha256"), name], base)
    }

    /// `release` with its notes set to `body`.
    fn with_body(mut release: Value, body: &str) -> Value {
        release["body"] = json!(body);
        release
    }

    fn feed(releases: Vec<Value>) -> String {
        Value::Array(releases).to_string()
    }

    fn picked(releases: Vec<Value>, current: &str) -> Option<semver::Version> {
        parse_releases_for(&feed(releases), &v(current), Platform::Windows)
            .map(|offer| offer.version)
    }

    #[test]
    fn picks_the_newest_pre_release() {
        let json = feed(vec![
            complete("v0.5.1-alpha", BASE),
            complete("v0.6.0-beta.1", BASE),
            complete("v0.5.2-alpha", BASE),
        ]);
        let offer =
            parse_releases_for(&json, &v("0.5.0-alpha"), Platform::Windows).expect("an offer");
        let name = "rustling-tulip-0.6.0-beta.1-setup.exe";
        assert_eq!(offer.version, v("0.6.0-beta.1"));
        assert_eq!(offer.installer_name, name);
        assert_eq!(offer.installer_url, format!("{BASE}/dl/{name}"));
        assert_eq!(offer.sha256_url, format!("{BASE}/dl/{name}.sha256"));
    }

    #[test]
    fn skips_a_draft() {
        let mut draft = complete("v0.7.0", BASE);
        draft["draft"] = json!(true);
        assert_eq!(
            picked(vec![draft, complete("v0.6.0", BASE)], "0.5.0"),
            Some(v("0.6.0"))
        );
    }

    #[test]
    fn skips_a_release_missing_either_asset() {
        let no_hash = release("v0.8.0", &[installer_name("v0.8.0")], BASE);
        let no_installer = release(
            "v0.7.0",
            &[format!("{}.sha256", installer_name("v0.7.0"))],
            BASE,
        );
        assert_eq!(
            picked(
                vec![no_hash, no_installer, complete("v0.6.0", BASE)],
                "0.5.0"
            ),
            Some(v("0.6.0"))
        );
        let no_hash = release("v0.8.0", &[installer_name("v0.8.0")], BASE);
        assert_eq!(picked(vec![no_hash], "0.5.0"), None);
    }

    #[test]
    fn skips_one_not_newer() {
        assert_eq!(
            picked(
                vec![complete("v0.5.0", BASE), complete("v0.4.0", BASE)],
                "0.5.0"
            ),
            None
        );
        assert_eq!(
            picked(vec![complete("v0.5.0", BASE)], "0.5.0-alpha"),
            Some(v("0.5.0"))
        );
    }

    #[test]
    fn skips_an_unparsable_tag() {
        let releases = vec![
            complete("vnext", BASE),
            complete("0.9.0", BASE),
            complete("v0.8", BASE),
            complete("v0.6.0", BASE),
        ];
        assert_eq!(picked(releases, "0.5.0"), Some(v("0.6.0")));
    }

    #[test]
    fn picks_0_6_0_over_0_6_0_alpha() {
        let alpha_first = vec![complete("v0.6.0-alpha", BASE), complete("v0.6.0", BASE)];
        let alpha_last = vec![complete("v0.6.0", BASE), complete("v0.6.0-alpha", BASE)];
        assert_eq!(picked(alpha_first, "0.5.0"), Some(v("0.6.0")));
        assert_eq!(picked(alpha_last, "0.5.0"), Some(v("0.6.0")));
    }

    #[test]
    fn asset_name_follows_the_platform() {
        assert_eq!(
            asset_name("0.9.0-alpha", Platform::Windows),
            "rustling-tulip-0.9.0-alpha-setup.exe"
        );
        assert_eq!(
            asset_name("0.9.0-alpha", Platform::MacArm64),
            "rustling-tulip-0.9.0-alpha-macos-arm64.zip"
        );
    }

    /// A release tagged `tag` carrying both the Windows pair and the mac zip
    /// pair.
    fn complete_both(tag: &str, base: &str) -> Value {
        let raw = tag.trim_start_matches('v');
        let windows = asset_name(raw, Platform::Windows);
        let mac = asset_name(raw, Platform::MacArm64);
        release(
            tag,
            &[
                format!("{windows}.sha256"),
                windows,
                format!("{mac}.sha256"),
                mac,
            ],
            base,
        )
    }

    /// A release tagged `tag` carrying only the mac zip pair.
    fn complete_mac(tag: &str, base: &str) -> Value {
        let name = asset_name(tag.trim_start_matches('v'), Platform::MacArm64);
        release(tag, &[format!("{name}.sha256"), name], base)
    }

    #[test]
    fn a_mac_client_is_offered_the_mac_zip() {
        let json = feed(vec![complete_both("v0.9.0-alpha", BASE)]);

        let offer = parse_releases_for(&json, &v("0.8.0"), Platform::MacArm64).expect("an offer");

        let name = "rustling-tulip-0.9.0-alpha-macos-arm64.zip";
        assert_eq!(offer.version, v("0.9.0-alpha"));
        assert_eq!(offer.installer_name, name);
        assert_eq!(offer.installer_url, format!("{BASE}/dl/{name}"));
        assert_eq!(offer.sha256_url, format!("{BASE}/dl/{name}.sha256"));
    }

    #[test]
    fn a_windows_client_ignores_the_mac_assets() {
        let json = feed(vec![complete_both("v0.9.0-alpha", BASE)]);

        let offer = parse_releases_for(&json, &v("0.8.0"), Platform::Windows).expect("an offer");

        let name = "rustling-tulip-0.9.0-alpha-setup.exe";
        assert_eq!(offer.version, v("0.9.0-alpha"));
        assert_eq!(offer.installer_name, name);
        assert_eq!(offer.installer_url, format!("{BASE}/dl/{name}"));
        assert_eq!(offer.sha256_url, format!("{BASE}/dl/{name}.sha256"));
    }

    #[test]
    fn a_release_missing_this_platforms_pair_is_skipped() {
        let newer_windows_only = feed(vec![
            complete("v0.9.0", BASE),
            complete_both("v0.8.0", BASE),
        ]);

        assert_eq!(
            parse_releases_for(&newer_windows_only, &v("0.5.0"), Platform::MacArm64)
                .map(|offer| offer.version),
            Some(v("0.8.0"))
        );

        let mac_only = feed(vec![complete_mac("v0.9.0", BASE)]);
        assert_eq!(
            parse_releases_for(&mac_only, &v("0.5.0"), Platform::Windows),
            None
        );
    }

    const HASH: &str = "ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01";

    #[test]
    fn a_sha256_line_naming_the_installer_parses() {
        let expected: [u8; 32] = std::array::from_fn(|i| if i % 2 == 0 { 0xab } else { 0x01 });
        let name = name();
        let parsed =
            parse_sha256(&format!("{HASH}  {name}\n"), &name).expect("a right line parses");
        assert_eq!(parsed, expected);
        assert_eq!(
            parse_sha256(&format!("{HASH}  {name}"), &name).expect("no newline"),
            expected
        );
    }

    #[test]
    fn a_sha256_line_naming_another_file_is_refused() {
        let other = "rustling-tulip-0.5.0-setup.exe";
        let name = name();
        assert!(parse_sha256(&format!("{HASH}  {other}\n"), &name).is_err());
        assert!(
            parse_sha256(&format!("{HASH} {name}\n"), &name).is_err(),
            "one space"
        );
    }

    #[test]
    fn a_short_sha256_is_refused() {
        let name = name();
        assert!(parse_sha256(&format!("{}  {name}\n", &HASH[..62]), &name).is_err());
        assert!(
            parse_sha256(&format!("{HASH}00  {name}\n"), &name).is_err(),
            "too long"
        );
    }

    #[test]
    fn a_non_hex_sha256_is_refused() {
        let name = name();
        assert!(parse_sha256(&format!("zz{}  {name}\n", &HASH[2..]), &name).is_err());
    }

    #[test]
    fn a_crlf_sha256_line_is_tolerated() {
        let name = name();
        assert!(parse_sha256(&format!("{HASH}  {name}\r\n"), &name).is_ok());
    }

    /// A local HTTP server answering canned bodies by path, 404 otherwise, and
    /// reporting each request's path and lower-cased head.
    struct FeedServer {
        base: String,
        seen: mpsc::Receiver<(String, String)>,
    }

    impl FeedServer {
        fn requests(&self) -> Vec<(String, String)> {
            self.seen.try_iter().collect()
        }

        fn paths(requests: &[(String, String)]) -> Vec<&str> {
            requests.iter().map(|(path, _)| path.as_str()).collect()
        }
    }

    type Routes = Vec<(String, Vec<u8>)>;

    /// How a route writes its body.
    enum Pace {
        /// All of it at once, then the connection closes.
        Whole,
        /// The body in pieces of [`PACED_PIECE`] bytes, one each time the
        /// test asks for the next.
        Asked(tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<()>>),
        /// The first half of it, then silence until the client hangs up.
        Stall,
    }

    /// One route's body and the pace it is written at.
    struct Paced {
        bytes: Vec<u8>,
        pace: Pace,
    }

    fn serve(routes: impl FnOnce(&str) -> Routes) -> FeedServer {
        serve_paced(|base| {
            routes(base)
                .into_iter()
                .map(|(path, bytes)| {
                    (
                        path,
                        Paced {
                            bytes,
                            pace: Pace::Whole,
                        },
                    )
                })
                .collect()
        })
    }

    /// [`serve`] for routes that write their bodies at their own pace.
    fn serve_paced(routes: impl FnOnce(&str) -> Vec<(String, Paced)>) -> FeedServer {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the feed server");
        listener
            .set_nonblocking(true)
            .expect("a non-blocking listener");
        let base = format!("http://{}", listener.local_addr().expect("its address"));
        let routes = routes(&base);
        let (seen_tx, seen) = mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("the feed server's runtime");
            runtime.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(listener).expect("a tokio listener");
                while let Ok((stream, _)) = listener.accept().await {
                    answer(stream, &routes, &seen_tx).await;
                }
            });
        });
        FeedServer { base, seen }
    }

    async fn answer(
        mut stream: tokio::net::TcpStream,
        routes: &[(String, Paced)],
        seen: &mpsc::Sender<(String, String)>,
    ) {
        let mut head = Vec::new();
        let mut buffer = [0_u8; 1024];
        while !head.windows(4).any(|window| window == b"\r\n\r\n") {
            match stream.read(&mut buffer).await {
                Ok(0) | Err(_) => return,
                Ok(read) => head.extend_from_slice(&buffer[..read]),
            }
        }
        let head = String::from_utf8_lossy(&head).to_lowercase();
        let path = head
            .split_whitespace()
            .nth(1)
            .unwrap_or_default()
            .to_owned();
        let route = routes
            .iter()
            .find(|(route, _)| route.to_lowercase() == path);
        let _ = seen.send((path, head.clone()));
        if let Some((_, paced)) = route {
            write_paced(&mut stream, paced).await;
        } else {
            let body = b"not found";
            write_head(&mut stream, "404 Not Found", body.len()).await;
            let _ = stream.write_all(body).await;
            let _ = stream.shutdown().await;
        }
    }

    /// Writes `paced`'s head and body at its pace, then closes the stream.
    async fn write_paced(stream: &mut tokio::net::TcpStream, paced: &Paced) {
        write_head(stream, "200 OK", paced.bytes.len()).await;
        match &paced.pace {
            Pace::Whole => {
                let _ = stream.write_all(&paced.bytes).await;
            }
            Pace::Asked(asked) => {
                let mut asked = asked.lock().await;
                for piece in paced.bytes.chunks(PACED_PIECE) {
                    if asked.recv().await.is_none() {
                        return;
                    }
                    let _ = stream.write_all(piece).await;
                }
            }
            Pace::Stall => {
                let half = paced.bytes.len() / 2;
                let _ = stream.write_all(&paced.bytes[..half]).await;
                let mut discard = [0_u8; 1024];
                loop {
                    match stream.read(&mut discard).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
            }
        }
        let _ = stream.shutdown().await;
    }

    /// Writes `status`'s head with a `length`-byte body following it.
    async fn write_head(stream: &mut tokio::net::TcpStream, status: &str, length: usize) {
        let response =
            format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(response.as_bytes()).await;
    }

    fn hex_of(bytes: &[u8]) -> String {
        use std::fmt::Write as _;
        Sha256::digest(bytes)
            .iter()
            .fold(String::new(), |mut hex, b| {
                let _ = write!(hex, "{b:02x}");
                hex
            })
    }

    /// The notes `release_routes` serves with its release.
    const RELEASE_NOTES: &str = "### Added\n\n- an update's notes";

    /// One release, `version`, serving `installer` and a `.sha256` of `hashed`.
    fn release_routes(
        version: &'static str,
        installer: &'static [u8],
        hashed: &'static [u8],
    ) -> impl FnOnce(&str) -> Routes {
        move |base| {
            let tag = format!("v{version}");
            let name = current_asset(&tag);
            vec![
                (
                    FEED_PATH.to_owned(),
                    feed(vec![with_body(
                        release(&tag, &[format!("{name}.sha256"), name.clone()], base),
                        RELEASE_NOTES,
                    )])
                    .into_bytes(),
                ),
                (
                    format!("/dl/{name}.sha256"),
                    format!("{}  {name}\n", hex_of(hashed)).into_bytes(),
                ),
                (format!("/dl/{name}"), installer.to_vec()),
            ]
        }
    }

    /// The installer a paced download serves, which [`Pace::Asked`] writes in
    /// four pieces of [`PACED_PIECE`] bytes.
    const PACED_INSTALLER_LEN: usize = 4 * PACED_PIECE;
    const PACED_PIECE: usize = 30 * 1024;

    /// One release serving an installer of [`PACED_INSTALLER_LEN`] bytes at
    /// `pace`, and the `.sha256` of all of it, served whole.
    fn paced_routes(pace: Pace) -> impl FnOnce(&str) -> Vec<(String, Paced)> {
        move |base| {
            let tag = "v0.6.0";
            let name = current_asset(tag);
            let installer = vec![b'x'; PACED_INSTALLER_LEN];
            let feed_body = feed(vec![with_body(
                release(tag, &[format!("{name}.sha256"), name.clone()], base),
                RELEASE_NOTES,
            )]);
            vec![
                (
                    FEED_PATH.to_owned(),
                    Paced {
                        bytes: feed_body.into_bytes(),
                        pace: Pace::Whole,
                    },
                ),
                (
                    format!("/dl/{name}.sha256"),
                    Paced {
                        bytes: format!("{}  {name}\n", hex_of(&installer)).into_bytes(),
                        pace: Pace::Whole,
                    },
                ),
                (
                    format!("/dl/{name}"),
                    Paced {
                        bytes: installer,
                        pace,
                    },
                ),
            ]
        }
    }

    /// The offer [`paced_routes`] serves at `base`.
    fn paced_offer(base: &str) -> Offer {
        let installer_name = name();
        Offer {
            version: v("0.6.0"),
            installer_url: format!("{base}/dl/{installer_name}"),
            sha256_url: format!("{base}/dl/{installer_name}.sha256"),
            installer_name,
            notes: String::new(),
        }
    }

    /// A fresh updates root, not yet created.
    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "rt-update-{name}-{}",
            uuid::Uuid::new_v4().simple()
        ))
    }

    fn check(server: &FeedServer, current: &str, root: &Path) -> anyhow::Result<Option<Ready>> {
        let (done_tx, done) = mpsc::channel();
        let (base, current, root) = (server.base.clone(), v(current), root.to_path_buf());
        std::thread::spawn(move || {
            let _ = done_tx.send(check_and_download(&current, &root, &base));
        });
        done.recv_timeout(HANG_GUARD)
            .expect("hung: check_and_download never returned")
    }

    fn remove(root: &Path) {
        if let Err(err) = std::fs::remove_dir_all(root) {
            tracing::warn!("could not remove {}: {err}", root.display());
        }
    }

    /// A fresh scratch folder holding a `last-result.json` of an update from
    /// 0.5.0 to 0.6.0; returns the folder and the file.
    fn last_result_file(name: &str) -> (PathBuf, PathBuf) {
        let root = scratch(name);
        std::fs::create_dir_all(&root).expect("create the scratch folder");
        let file = root.join("last-result.json");
        let body = json!({"from": "0.5.0", "to": "0.6.0", "ok": true, "message": "Updated."});
        std::fs::write(&file, body.to_string()).expect("write the last result");
        (root, file)
    }

    fn expected_last_result() -> LastResult {
        LastResult {
            from: Some("0.5.0".to_owned()),
            to: "0.6.0".to_owned(),
            ok: true,
            message: "Updated.".to_owned(),
        }
    }

    #[test]
    fn read_last_result_leaves_the_file() {
        let (root, file) = last_result_file("read-last");

        let result = read_last_result(&file);

        assert_eq!(result, Some(expected_last_result()));
        assert!(file.exists(), "the read leaves the file for the app");
        remove(&root);
    }

    #[test]
    fn take_last_result_deletes_the_file() {
        let (root, file) = last_result_file("take-last");

        let result = take_last_result(&file);

        assert_eq!(result, Some(expected_last_result()));
        assert!(!file.exists(), "the take deletes the file");
        remove(&root);
    }

    #[test]
    fn read_last_result_of_a_missing_file_is_none() {
        let root = scratch("missing-last");

        assert_eq!(read_last_result(&root.join("last-result.json")), None);
    }

    #[test]
    fn a_newer_release_downloads_and_verifies() {
        let server = serve(release_routes("0.6.0", INSTALLER, INSTALLER));
        let root = scratch("verified");

        let ready = check(&server, "0.5.0", &root)
            .expect("the download verifies")
            .expect("an update is ready");

        assert_eq!(ready.version, v("0.6.0"));
        assert_eq!(
            std::fs::read(&ready.path).expect("read the installer"),
            INSTALLER
        );
        assert_eq!(
            ready.path.file_name().and_then(|n| n.to_str()),
            Some(name().as_str())
        );
        let folder = ready.path.parent().expect("the download's folder");
        assert_eq!(folder.parent(), Some(root.as_path()));
        let folder_name = folder.file_name().and_then(|n| n.to_str()).expect("a name");
        let random = folder_name
            .strip_prefix("0.6.0-")
            .expect("<version>-<random>");
        assert!(
            random.len() == 8 && random.chars().all(|c| c.is_ascii_hexdigit()),
            "{folder_name}"
        );
        let requests = server.requests();
        assert_eq!(
            FeedServer::paths(&requests),
            [
                FEED_PATH.to_owned(),
                format!("/dl/{}.sha256", name()),
                format!("/dl/{}", name())
            ]
        );
        let feed_head = &requests[0].1;
        assert!(
            feed_head.contains("user-agent: rustling-tulip/0.5.0\r\n"),
            "{feed_head}"
        );
        assert!(
            feed_head.contains("accept: application/vnd.github+json\r\n"),
            "{feed_head}"
        );
        drop(ready);
        remove(&root);
    }

    /// The stall bound the paced download tests give their client.
    const TEST_STALL: Duration = Duration::from_secs(2);

    /// Waits until the one download under `root` has `length` bytes in its
    /// file. The guard is real time: the test's own clock stands still.
    async fn downloaded(root: &Path, length: usize) {
        let held = || {
            let folder = std::fs::read_dir(root).ok()?.next()?.ok()?.path();
            Some(std::fs::metadata(folder.join(name())).ok()?.len())
        };
        let hung = std::time::Instant::now() + HANG_GUARD;
        while held().is_none_or(|held| held < length as u64) {
            assert!(
                std::time::Instant::now() < hung,
                "hung: the file never held {length} bytes"
            );
            tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(2)))
                .await
                .expect("a pause between two looks");
        }
    }

    /// The client's clock moves only when the test moves it, each time by less
    /// than the stall bound and, over the whole transfer, by more than it, so
    /// a busy machine cannot make a piece late.
    #[tokio::test(start_paused = true)]
    async fn a_slow_download_that_keeps_sending_finishes() {
        let (ask, asked) = tokio::sync::mpsc::unbounded_channel();
        let server = serve_paced(paced_routes(Pace::Asked(asked.into())));
        let root = scratch("slow");
        let client = stalling_client(&v("0.5.0"), TEST_STALL).expect("the update client");
        let offer = paced_offer(&server.base);
        // A paused clock runs ahead while the runtime is idle, but not while a
        // blocking task runs.
        let (still, until) = mpsc::channel::<()>();
        let holding = tokio::task::spawn_blocking(move || until.recv().is_err());
        let began = tokio::time::Instant::now();

        let sending = async {
            downloaded(&root, 0).await;
            for piece in 1..=PACED_INSTALLER_LEN / PACED_PIECE {
                tokio::time::advance(TEST_STALL * 3 / 4).await;
                ask.send(()).expect("the server waits to be asked");
                downloaded(&root, piece * PACED_PIECE).await;
            }
            Ok(())
        };
        let (ready, ()) = tokio::try_join!(download(&client, &offer, &root), sending)
            .expect("a download that keeps sending finishes");

        assert!(
            began.elapsed() > TEST_STALL,
            "the transfer outlasts the bound"
        );
        drop(still);
        assert!(holding.await.expect("the clock's holder"), "it was let go");

        assert_eq!(ready.version, v("0.6.0"));
        assert_eq!(
            std::fs::read(&ready.path).expect("read the installer"),
            vec![b'x'; PACED_INSTALLER_LEN]
        );
        assert_eq!(
            ready.path.file_name().and_then(|n| n.to_str()),
            Some(name().as_str())
        );
        drop(ready);
        remove(&root);
    }

    #[tokio::test]
    async fn a_stalled_download_fails_and_deletes_its_folder() {
        let server = serve_paced(paced_routes(Pace::Stall));
        let root = scratch("stalled");
        let client = stalling_client(&v("0.5.0"), TEST_STALL).expect("the update client");
        let offer = paced_offer(&server.base);

        let err = tokio::time::timeout(HANG_GUARD, download(&client, &offer, &root))
            .await
            .expect("hung: the download never returned")
            .expect_err("a download that stops sending is refused");

        assert!(err.to_string().contains("downloading"), "{err}");
        let timed_out = err
            .chain()
            .filter_map(|cause| cause.downcast_ref::<reqwest::Error>())
            .any(reqwest::Error::is_timeout);
        assert!(timed_out, "not a stall timeout: {err:#}");
        let left: Vec<_> = std::fs::read_dir(&root)
            .expect("the updates root exists")
            .collect();
        assert!(left.is_empty(), "left behind: {left:?}");
        remove(&root);
    }

    #[test]
    fn a_hash_mismatch_deletes_the_download() {
        let server = serve(release_routes("0.6.0", INSTALLER, b"some other installer"));
        let root = scratch("mismatch");

        let err = check(&server, "0.5.0", &root).expect_err("a mismatched download is refused");

        assert_eq!(err.to_string(), HASH_MISMATCH);
        let left: Vec<_> = std::fs::read_dir(&root)
            .expect("the updates root exists")
            .collect();
        assert!(left.is_empty(), "left behind: {left:?}");
        assert_eq!(
            FeedServer::paths(&server.requests()),
            [
                FEED_PATH.to_owned(),
                format!("/dl/{}.sha256", name()),
                format!("/dl/{}", name())
            ]
        );
        remove(&root);
    }

    #[test]
    fn no_newer_release_downloads_nothing() {
        let server = serve(release_routes("0.5.0", INSTALLER, INSTALLER));
        let root = scratch("none");

        let found = check(&server, "0.5.0", &root).expect("the check succeeds");

        assert!(found.is_none(), "offered {found:?}");
        assert_eq!(FeedServer::paths(&server.requests()), [FEED_PATH]);
        assert!(!root.exists(), "the updates root was created");
    }

    #[cfg(windows)]
    #[test]
    fn the_verified_file_cannot_be_replaced_while_ready_is_held() {
        let server = serve(release_routes("0.6.0", INSTALLER, INSTALLER));
        let root = scratch("held");
        let ready = check(&server, "0.5.0", &root)
            .expect("the download verifies")
            .expect("an update is ready");
        let decoy = root.join("decoy.exe");
        std::fs::write(&decoy, b"decoy").expect("write the decoy");

        assert!(
            std::fs::rename(&decoy, &ready.path).is_err(),
            "a rename over the verified file succeeded"
        );
        assert!(
            std::fs::OpenOptions::new()
                .write(true)
                .open(&ready.path)
                .is_err(),
            "the verified file opened for write"
        );
        assert!(
            std::fs::remove_file(&ready.path).is_err(),
            "the verified file was deleted"
        );
        assert_eq!(
            std::fs::read(&ready.path).expect("read the installer"),
            INSTALLER
        );

        let path = ready.path.clone();
        drop(ready);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("the file opens for write once Ready is dropped");
        remove(&root);
    }

    /// [`fetch_changelog`] against `server`, off this thread and bounded by
    /// [`HANG_GUARD`].
    fn fetched_changelog(
        server: &FeedServer,
        after: Option<&str>,
        through: &str,
    ) -> anyhow::Result<String> {
        let (done_tx, done) = mpsc::channel();
        let (base, after, through) = (server.base.clone(), after.map(v), v(through));
        std::thread::spawn(move || {
            let _ = done_tx.send(fetch_changelog(after.as_ref(), &through, &base));
        });
        done.recv_timeout(HANG_GUARD)
            .expect("hung: fetch_changelog never returned")
    }

    #[test]
    fn changelog_covers_every_release_after_the_last_version_newest_first() {
        let json = feed(vec![
            with_body(complete("v0.5.0-alpha", BASE), "five"),
            with_body(complete("v0.6.0-alpha", BASE), "six"),
            with_body(complete("v0.7.0-alpha", BASE), "seven"),
            with_body(complete("v0.8.0-alpha", BASE), "eight"),
        ]);

        let text = parse_changelog(&json, Some(&v("0.5.0-alpha")), &v("0.7.0-alpha"))
            .expect("the feed decodes");

        assert_eq!(text, "## v0.7.0-alpha\n\nseven\n\n## v0.6.0-alpha\n\nsix");
    }

    #[test]
    fn changelog_with_no_last_version_is_the_new_release_alone() {
        let json = feed(vec![
            with_body(complete("v0.6.0-alpha", BASE), "six"),
            with_body(complete("v0.7.0-alpha", BASE), "seven"),
        ]);

        let text = parse_changelog(&json, None, &v("0.7.0-alpha")).expect("the feed decodes");

        assert_eq!(text, "## v0.7.0-alpha\n\nseven");
    }

    #[test]
    fn changelog_includes_a_release_without_installer_assets() {
        let json = feed(vec![with_body(release("v0.6.0", &[], BASE), "six")]);

        let text = parse_changelog(&json, None, &v("0.6.0")).expect("the feed decodes");

        assert_eq!(text, "## v0.6.0\n\nsix");
    }

    #[test]
    fn changelog_leaves_out_drafts_bad_tags_and_empty_notes() {
        let mut draft = with_body(complete("v0.6.0", BASE), "a draft");
        draft["draft"] = json!(true);
        let mut null_body = complete("v0.7.0", BASE);
        null_body["body"] = Value::Null;
        let json = feed(vec![
            with_body(complete("v0.5.0", BASE), "kept"),
            draft,
            with_body(release("nightly", &[], BASE), "a nightly"),
            null_body,
            with_body(complete("v0.8.0", BASE), "  \n"),
        ]);

        let text =
            parse_changelog(&json, Some(&v("0.4.0")), &v("0.8.0")).expect("the feed decodes");

        assert_eq!(text, "## v0.5.0\n\nkept");
    }

    #[test]
    fn changelog_turns_crlf_into_lf_and_trims() {
        let json = feed(vec![with_body(
            complete("v0.6.0", BASE),
            "\r\n### Fixed\r\n\r\n- a fix\r\n",
        )]);

        let text = parse_changelog(&json, None, &v("0.6.0")).expect("the feed decodes");

        assert_eq!(text, "## v0.6.0\n\n### Fixed\n\n- a fix");
    }

    #[test]
    fn an_empty_range_is_an_empty_changelog() {
        let json = feed(vec![with_body(complete("v0.6.0", BASE), "six")]);

        let text =
            parse_changelog(&json, Some(&v("0.6.0")), &v("0.6.0")).expect("the feed decodes");

        assert!(text.is_empty(), "{text:?}");
    }

    #[test]
    fn a_feed_that_does_not_decode_is_a_changelog_error() {
        assert!(parse_changelog("not json", None, &v("0.6.0")).is_err());
    }

    #[test]
    fn an_offer_carries_the_notes_since_the_running_version() {
        let json = feed(vec![
            with_body(complete("v0.5.0", BASE), "five"),
            with_body(complete("v0.6.0", BASE), "six"),
            with_body(complete("v0.7.0", BASE), "seven"),
        ]);

        let offer = parse_releases_for(&json, &v("0.5.0"), Platform::Windows).expect("an offer");

        assert_eq!(offer.version, v("0.7.0"));
        assert_eq!(offer.notes, "## v0.7.0\n\nseven\n\n## v0.6.0\n\nsix");
    }

    #[test]
    fn a_downloaded_update_carries_its_notes() {
        let server = serve(release_routes("0.6.0", INSTALLER, INSTALLER));
        let root = scratch("notes");

        let ready = check(&server, "0.5.0", &root)
            .expect("the download verifies")
            .expect("an update is ready");

        assert_eq!(ready.notes, format!("## v0.6.0\n\n{RELEASE_NOTES}"));
        remove(&root);
    }

    #[test]
    fn fetch_changelog_reads_the_range_from_the_feed() {
        let server = serve(|base| {
            vec![(
                FEED_PATH.to_owned(),
                feed(vec![
                    with_body(complete("v0.5.0", base), "five"),
                    with_body(complete("v0.6.0", base), "six"),
                    with_body(complete("v0.7.0", base), "seven"),
                ])
                .into_bytes(),
            )]
        });

        let text = fetched_changelog(&server, Some("0.5.0"), "0.7.0").expect("the feed decodes");

        assert_eq!(text, "## v0.7.0\n\nseven\n\n## v0.6.0\n\nsix");
        assert_eq!(FeedServer::paths(&server.requests()), [FEED_PATH]);
    }

    #[test]
    fn fetch_changelog_fails_when_the_feed_is_missing() {
        let server = serve(|_base| Vec::new());

        assert!(fetched_changelog(&server, None, "0.7.0").is_err());
    }

    #[test]
    fn breaks_of_reads_both_kinds_and_ignores_others() {
        assert_eq!(
            breaks_of("<!-- breaks: sessions, protocol, colours -->\nNotes"),
            Breaks {
                sessions: true,
                protocol: true
            }
        );
        assert_eq!(
            breaks_of("<!-- breaks: sessions -->"),
            Breaks {
                sessions: true,
                protocol: false
            }
        );
        assert_eq!(
            breaks_of("<!--breaks:protocol-->"),
            Breaks {
                sessions: false,
                protocol: true
            }
        );
        assert_eq!(
            breaks_of("Notes\r\n  <!-- BREAKS: sessions, protocol -->  \r\n"),
            Breaks {
                sessions: true,
                protocol: true
            }
        );
    }

    #[test]
    fn breaks_of_without_a_marker_is_nothing() {
        for body in [
            "### Fixed\n\n- a fix",
            "breaks: sessions",
            "<!-- note: sessions -->",
            "This release breaks: sessions, protocol <!-- breaks: sessions -->",
            "",
        ] {
            assert_eq!(breaks_of(body), Breaks::default(), "{body:?}");
        }
    }

    #[test]
    fn the_marker_is_not_shown_in_the_notes() {
        let json = feed(vec![
            with_body(complete("v0.5.0", BASE), "five"),
            with_body(
                complete("v0.6.0", BASE),
                "<!-- breaks: sessions -->\r\n### Fixed\r\n\r\n- a fix",
            ),
            with_body(complete("v0.7.0", BASE), "  <!--breaks:protocol-->  "),
        ]);

        let text =
            parse_changelog(&json, Some(&v("0.4.0")), &v("0.7.0")).expect("the feed decodes");
        let offer = parse_releases_for(&json, &v("0.5.0"), Platform::Windows).expect("an offer");

        assert_eq!(
            text,
            "## v0.6.0\n\n### Fixed\n\n- a fix\n\n## v0.5.0\n\nfive"
        );
        assert_eq!(offer.notes, "## v0.6.0\n\n### Fixed\n\n- a fix");
        assert!(!text.contains("<!--"), "{text:?}");
    }

    /// [`breaks_since`] against a feed of `releases`, off this thread and
    /// bounded by [`HANG_GUARD`]; it asserts the feed is fetched once.
    fn fetched_breaks(
        releases: Vec<(&'static str, &'static str)>,
        from: &str,
    ) -> Option<BreaksOffer> {
        let server = serve(move |base| {
            let releases = releases
                .into_iter()
                .map(|(tag, body)| with_body(complete(tag, base), body))
                .collect();
            vec![(FEED_PATH.to_owned(), feed(releases).into_bytes())]
        });
        let (done_tx, done) = mpsc::channel();
        let (base, from) = (server.base.clone(), v(from));
        std::thread::spawn(move || {
            let _ = done_tx.send(breaks_since(&from, &base));
        });
        let offer = done
            .recv_timeout(HANG_GUARD)
            .expect("hung: breaks_since never returned")
            .expect("the feed decodes");
        assert_eq!(FeedServer::paths(&server.requests()), [FEED_PATH]);
        offer
    }

    #[test]
    fn breaks_since_combines_every_release_in_the_gap() {
        let offer = fetched_breaks(
            vec![
                ("v1.0.0", "one"),
                ("v1.1.0", "<!-- breaks: sessions -->\nOne one"),
                ("v1.2.0", "One two"),
            ],
            "1.0.0",
        );

        assert_eq!(
            offer,
            Some(BreaksOffer {
                newest: v("1.2.0"),
                breaks: Breaks {
                    sessions: true,
                    protocol: false
                },
            })
        );
    }

    #[test]
    fn breaks_since_ignores_releases_at_or_below_from() {
        let offer = fetched_breaks(
            vec![
                ("v1.0.0", "<!-- breaks: sessions -->\nOne"),
                ("v1.1.0", "<!-- breaks: protocol -->\nOne one"),
                ("v1.2.0", "One two"),
            ],
            "1.1.0",
        );

        assert_eq!(
            offer,
            Some(BreaksOffer {
                newest: v("1.2.0"),
                breaks: Breaks::default(),
            })
        );
    }

    /// [`newest_release`] against a feed whose body is `body`, off this
    /// thread and bounded by [`HANG_GUARD`], and the paths the feed server
    /// was asked for.
    fn served_newest(body: String) -> (anyhow::Result<Option<semver::Version>>, Vec<String>) {
        let server = serve(move |_| vec![(FEED_PATH.to_owned(), body.into_bytes())]);
        let (done_tx, done) = mpsc::channel();
        let base = server.base.clone();
        std::thread::spawn(move || {
            let _ = done_tx.send(newest_release(&base));
        });
        let newest = done
            .recv_timeout(HANG_GUARD)
            .expect("hung: newest_release never returned");
        let requests = server.requests();
        let paths = FeedServer::paths(&requests)
            .into_iter()
            .map(str::to_owned)
            .collect();
        (newest, paths)
    }

    /// The newest release [`newest_release`] reads from a feed whose body is
    /// `body`; it asserts the feed is fetched once and decodes.
    fn fetched_newest(body: String) -> Option<semver::Version> {
        let (newest, paths) = served_newest(body);
        assert_eq!(paths, [FEED_PATH]);
        newest.expect("the feed decodes")
    }

    #[test]
    fn newest_release_is_the_newest_non_draft_semver_tag() {
        let mut draft = complete("v9.0.0", BASE);
        draft["draft"] = json!(true);
        let body = feed(vec![
            complete("v1.0.0", BASE),
            complete("v1.2.0", BASE),
            draft,
            complete("nightly", BASE),
        ]);

        assert_eq!(fetched_newest(body), Some(v("1.2.0")));
    }

    #[test]
    fn newest_release_counts_a_pre_release() {
        let body = feed(vec![
            complete("v1.2.0", BASE),
            complete("v1.3.0-alpha", BASE),
        ]);

        assert_eq!(fetched_newest(body), Some(v("1.3.0-alpha")));
    }

    #[test]
    fn newest_release_ignores_assets() {
        let body = feed(vec![complete("v1.0.0", BASE), release("v1.1.0", &[], BASE)]);

        assert_eq!(fetched_newest(body), Some(v("1.1.0")));
    }

    #[test]
    fn a_feed_that_does_not_decode_is_a_newest_release_error() {
        let (newest, paths) = served_newest("not a feed".to_owned());

        assert_eq!(paths, [FEED_PATH]);
        assert!(newest.is_err(), "{newest:?}");
    }

    #[test]
    fn newest_release_reads_nothing_from_an_empty_feed() {
        assert_eq!(fetched_newest(feed(Vec::new())), None);
    }

    /// The only test that sets the process-wide config.
    #[test]
    fn set_tls_config_is_applied_to_both_clients() {
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the default protocol versions")
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();

        set_tls_config(config);

        let stalling = stalling_client(&v("1.0.0"), HANG_GUARD);
        assert!(stalling.is_ok(), "{:?}", stalling.err());
        let within = http_client_within(&v("1.0.0"), HANG_GUARD);
        assert!(within.is_ok(), "{:?}", within.err());
    }

    #[test]
    fn breaks_since_with_nothing_newer_is_none() {
        let offer = fetched_breaks(
            vec![("v1.0.0", "one"), ("v1.1.0", "<!-- breaks: protocol -->")],
            "1.1.0",
        );

        assert_eq!(offer, None);
    }

    #[test]
    fn the_update_mutex_spans_windows_sessions() {
        assert!(
            UPDATE_MUTEX.starts_with("Global\\"),
            "the update mutex is session-local: {UPDATE_MUTEX}"
        );
    }

    #[test]
    fn a_try_lock_outcome_maps_existing_and_denied_mutexes_to_held() {
        const ERROR_ACCESS_DENIED: u32 = 5;
        const ERROR_ALREADY_EXISTS: u32 = 183;
        const ERROR_INVALID_PARAMETER: u32 = 87;

        assert_eq!(
            mutex_outcome(Err(ERROR_ACCESS_DENIED), ERROR_ACCESS_DENIED),
            Ok(MutexOutcome::Held)
        );
        assert_eq!(
            mutex_outcome(Ok(()), ERROR_ALREADY_EXISTS),
            Ok(MutexOutcome::Held)
        );
        assert_eq!(mutex_outcome(Ok(()), 0), Ok(MutexOutcome::Acquired));
        assert_eq!(
            mutex_outcome(Err(ERROR_INVALID_PARAMETER), ERROR_INVALID_PARAMETER),
            Err(ERROR_INVALID_PARAMETER)
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_refused_try_lock_closes_the_mutex_handle() {
        let name = format!(
            r"Local\rustling-tulip-update-test-handle-{}",
            uuid::Uuid::new_v4().simple()
        );
        let (locked_tx, locked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = std::thread::spawn({
            let name = name.clone();
            move || {
                let hold = super::try_lock(&name)
                    .expect("create the test mutex")
                    .expect("the test mutex is free");
                locked_tx.send(()).expect("signal the hold");
                release_rx.recv().expect("wait for the release");
                drop(hold);
            }
        });
        locked_rx.recv().expect("the holder took the mutex");
        let refused = super::try_lock(&name).expect("refuse the held mutex");
        assert!(refused.is_none(), "the holder owns the mutex");
        release_tx.send(()).expect("release the holder");
        holder.join().expect("the holder thread ends");
        assert!(
            super::try_lock(&name)
                .expect("take the released mutex")
                .is_some(),
            "a refused attempt kept the mutex open"
        );
    }
}
