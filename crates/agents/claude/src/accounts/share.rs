//! The subscription share ledger: each saved account's trusted 7-day usage
//! readings, the rise between two of them priced as that account's share of
//! its plan, and the dollars added to the UTC hour the poll saw the rise in.
//!
//! The ledger is `share-ledger.json` in the account store root. Only the
//! account poll writes it, and only after a poll that changed it: atomically,
//! through a temp file beside it renamed over it. A file that does not parse
//! is renamed aside to `share-ledger.broken-<unix secs>.json` and a fresh
//! ledger starts; it is never written over in place.

use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use agent_api::accounts::{AccountPrice, ShareLedger};
use claude_accounts::pace::WindowReading;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

/// The ledger's file name in the account store root.
pub(crate) const LEDGER_FILE: &str = "share-ledger.json";

/// The ledger file's schema version.
const SCHEMA_VERSION: u64 = 1;

/// How far a 7-day window's reset may move between two readings and still be
/// the same window: the usage endpoint's reset times are not stable to the
/// second.
const SAME_WINDOW: SignedDuration = SignedDuration::from_secs(60);

/// How long an hour stays in the ledger: 400 days.
const KEEP: SignedDuration = SignedDuration::from_hours(400 * 24);

/// The monthly price of a plan the credential does not name, in US dollars.
const DEFAULT_PRICE_USD: f64 = 200.0;

/// Seconds in one hour.
const HOUR_SECS: i64 = 3600;

/// One account's trusted 7-day reading from a poll, with the monthly price of
/// its plan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShareReading<'a> {
    /// The store's identifier for the account: its number.
    pub(crate) key: &'a str,
    /// The account's identity, the same on every host that saves it; empty
    /// when unknown.
    pub(crate) identity: &'a str,
    pub(crate) reading: WindowReading,
    /// The monthly price of the account's plan ([`monthly_price`]).
    pub(crate) price_usd: f64,
}

/// An account's last trusted 7-day reading, and the price it was priced at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LastReading {
    pct: f64,
    /// The window's reset, RFC 3339.
    resets_at: String,
    price_usd: f64,
}

/// The ledger as its file holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ledger {
    schema_version: u64,
    /// Each account's last reading, by the store's identifier for it.
    accounts: BTreeMap<String, LastReading>,
    /// The share in US dollars per UTC hour, by the hour's start (RFC 3339).
    hours: BTreeMap<String, f64>,
    /// The part of each hour's share each non-empty account identity
    /// accounts for, by hour (the key format of `hours`) then identity;
    /// omitted while empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    identity_hours: BTreeMap<String, BTreeMap<String, f64>>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            accounts: BTreeMap::new(),
            hours: BTreeMap::new(),
            identity_hours: BTreeMap::new(),
        }
    }
}

/// The plan fields of a saved credential, and nothing else of it.
#[derive(Deserialize)]
struct PlanFile {
    #[serde(rename = "claudeAiOauth")]
    oauth: Option<PlanFields>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanFields {
    rate_limit_tier: Option<String>,
    subscription_type: Option<String>,
}

/// The monthly price, in US dollars, of the plan the saved `credential` text
/// names: `claudeAiOauth.rateLimitTier` `default_claude_max_20x` is $200 and
/// `default_claude_max_5x` $100; otherwise `subscriptionType` `pro` is
/// $20 (a Pro credential carries the tier `default_claude_ai`); anything else, a missing or unreadable credential included, is $200.
/// Reads only those two fields.
pub(crate) fn monthly_price(credential: Option<&str>) -> f64 {
    let plan = credential
        .and_then(|text| serde_json::from_str::<PlanFile>(text).ok())
        .and_then(|file| file.oauth);
    let (tier, subscription) = plan.map_or((None, None), |plan| {
        (plan.rate_limit_tier, plan.subscription_type)
    });
    match tier.as_deref() {
        Some("default_claude_max_20x") => DEFAULT_PRICE_USD,
        Some("default_claude_max_5x") => 100.0,
        _ if subscription.as_deref() == Some("pro") => 20.0,
        _ => DEFAULT_PRICE_USD,
    }
}

/// How many percentage points a 7-day window rose from `previous`, the
/// account's last reading, to `reading`: 0 with no previous reading (a
/// baseline); in the same window (resets within [`SAME_WINDOW`]) the rise,
/// never below 0; across a reset the whole new percentage.
fn rise(previous: Option<&LastReading>, reading: &WindowReading) -> f64 {
    let Some(previous) = previous else {
        return 0.0;
    };
    let Ok(previous_reset) = previous.resets_at.parse::<Timestamp>() else {
        return 0.0;
    };
    if reading.resets_at.duration_since(previous_reset).abs() <= SAME_WINDOW {
        (reading.pct - previous.pct).max(0.0)
    } else {
        reading.pct
    }
}

/// The share of `rise` percentage points of a plan at `price_usd` a month:
/// `rise / 100 × price × 7 / days in the UTC month of now`.
fn share_usd(rise: f64, price_usd: f64, now: Timestamp) -> f64 {
    let days = f64::from(now.to_zoned(TimeZone::UTC).date().days_in_month());
    rise / 100.0 * price_usd * 7.0 / days
}

/// The start of the UTC hour `now` falls in, RFC 3339.
fn hour_key(now: Timestamp) -> String {
    let start = now.as_second().div_euclid(HOUR_SECS) * HOUR_SECS;
    Timestamp::from_second(start).unwrap_or(now).to_string()
}

impl Ledger {
    /// Takes one poll's `readings` at `now`: each account's rise priced into
    /// the current UTC hour ([`Self::add_share`]), and its reading kept as
    /// its last. Whether the ledger changed.
    fn record(&mut self, readings: &[ShareReading<'_>], now: Timestamp) -> bool {
        let mut changed = false;
        for share in readings {
            let rise = rise(self.accounts.get(share.key), &share.reading);
            if rise > 0.0 {
                let usd = share_usd(rise, share.price_usd, now);
                self.add_share(&hour_key(now), share.identity, usd);
                changed = true;
            }
            let last = LastReading {
                pct: share.reading.pct,
                resets_at: share.reading.resets_at.to_string(),
                price_usd: share.price_usd,
            };
            if self.accounts.get(share.key) != Some(&last) {
                self.accounts.insert(share.key.to_owned(), last);
                changed = true;
            }
        }
        changed
    }

    /// Adds `usd` to `hour`'s total, and to `identity`'s part of it when
    /// `identity` is not empty.
    fn add_share(&mut self, hour: &str, identity: &str, usd: f64) {
        *self.hours.entry(hour.to_owned()).or_default() += usd;
        if !identity.is_empty() {
            *self
                .identity_hours
                .entry(hour.to_owned())
                .or_default()
                .entry(identity.to_owned())
                .or_default() += usd;
        }
    }

    /// Drops every hour that started more than [`KEEP`] before `now`, and
    /// every hour key that is no time, from the totals and the identities'
    /// parts alike.
    fn prune(&mut self, now: Timestamp) {
        let Ok(cutoff) = now.checked_sub(KEEP) else {
            return;
        };
        let keep = |hour: &String| hour.parse::<Timestamp>().is_ok_and(|start| start >= cutoff);
        self.hours.retain(|hour, _| keep(hour));
        self.identity_hours.retain(|hour, _| keep(hour));
    }
}

/// Records one poll's `readings` at `now` in the ledger at `path`, and
/// writes it only when they changed it. Whether it was written.
///
/// A missing file starts a fresh ledger. A file that does not parse, or has
/// another schema version, is renamed aside ([`set_aside`]) and a fresh
/// ledger starts; one that cannot be read or renamed aside is left as it is
/// and nothing is written.
pub(crate) fn record_poll(
    path: &Path,
    readings: &[ShareReading<'_>],
    now: Timestamp,
) -> io::Result<bool> {
    let Some(mut ledger) = open(path, now) else {
        return Ok(false);
    };
    if !ledger.record(readings, now) {
        return Ok(false);
    }
    ledger.prune(now);
    write_atomic(path, &ledger)?;
    Ok(true)
}

/// The ledger at `path` as the seam reads it ([`ShareLedger`]): its hours,
/// each identity's part of them, and each account's last price (with no
/// identity). Never writes or renames the file: a missing
/// file is an empty ledger; one that does not parse, or has another schema
/// version, is an error and stays where it is for the next poll to set aside.
pub(crate) fn read_ledger(path: &Path) -> io::Result<ShareLedger> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(ShareLedger::default());
        }
        Err(error) => return Err(error),
    };
    let ledger = serde_json::from_slice::<Ledger>(&bytes)
        .ok()
        .filter(|ledger| ledger.schema_version == SCHEMA_VERSION)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "the share ledger does not parse",
            )
        })?;
    let accounts = ledger
        .accounts
        .into_iter()
        .map(|(key, last)| AccountPrice {
            key,
            price_usd: last.price_usd,
            identity: String::new(),
        })
        .collect();
    Ok(ShareLedger {
        hours: ledger.hours,
        identity_hours: ledger.identity_hours,
        accounts,
    })
}

/// The ledger at `path`, as [`record_poll`] opens it; `None` when it may not
/// be written.
fn open(path: &Path, now: Timestamp) -> Option<Ledger> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(Ledger::default()),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "the share ledger could not be read; this poll records nothing");
            return None;
        }
    };
    match serde_json::from_slice::<Ledger>(&bytes) {
        Ok(ledger) if ledger.schema_version == SCHEMA_VERSION => Some(ledger),
        _ => set_aside(path, now).then(Ledger::default),
    }
}

/// Renames the ledger at `path` to `share-ledger.broken-<unix secs>.json`
/// beside it, with a warning; whether it was renamed.
fn set_aside(path: &Path, now: Timestamp) -> bool {
    let aside = path.with_file_name(format!("share-ledger.broken-{}.json", now.as_second()));
    match std::fs::rename(path, &aside) {
        Ok(()) => {
            tracing::warn!(
                path = %path.display(),
                aside = %aside.display(),
                "the share ledger did not parse; it was renamed aside and a fresh one starts"
            );
            true
        }
        Err(error) => {
            tracing::warn!(
                %error,
                path = %path.display(),
                "the share ledger did not parse and could not be renamed aside; this poll records nothing"
            );
            false
        }
    }
}

/// Writes `ledger` to a temp file beside `path` and renames it over `path`.
fn write_atomic(path: &Path, ledger: &Ledger) -> io::Result<()> {
    let text = serde_json::to_vec(ledger).map_err(io::Error::other)?;
    let temp: PathBuf = path.with_file_name(format!(".{LEDGER_FILE}.{}.tmp", std::process::id()));
    let written = write_temp(&temp, &text).and_then(|()| std::fs::rename(&temp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// Creates `temp`, writes `bytes` to it and flushes it to disk.
fn write_temp(temp: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::create(temp)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::{LEDGER_FILE, Ledger, ShareReading, monthly_price, read_ledger, record_poll};
    use agent_api::accounts::{AccountPrice, ShareLedger};
    use claude_accounts::pace::WindowReading;
    use jiff::{SignedDuration, Timestamp};
    use serde_json::json;
    use std::path::PathBuf;

    /// Mid-November 2026, a 30-day month.
    const NOW: &str = "2026-11-15T10:20:00Z";
    /// The hour `NOW` falls in.
    const HOUR: &str = "2026-11-15T10:00:00Z";
    /// A 7-day window's reset.
    const RESET: &str = "2026-11-18T06:00:00Z";

    fn at(text: &str) -> Timestamp {
        text.parse().expect("the test's time parses")
    }

    fn reading(key: &str, pct: f64, resets_at: Timestamp, price_usd: f64) -> ShareReading<'_> {
        ShareReading {
            key,
            identity: "",
            reading: WindowReading { pct, resets_at },
            price_usd,
        }
    }

    /// The share of `rise` points at `price` in a 30-day month.
    fn priced(rise: f64, price: f64) -> f64 {
        rise / 100.0 * price * 7.0 / 30.0
    }

    /// A ledger that read `first` then `second` of account 1 at $200.
    fn after(first: (f64, Timestamp), second: (f64, Timestamp)) -> Ledger {
        let mut ledger = Ledger::default();
        ledger.record(&[reading("1", first.0, first.1, 200.0)], at(NOW));
        ledger.record(&[reading("1", second.0, second.1, 200.0)], at(NOW));
        ledger
    }

    fn hour_of(ledger: &Ledger) -> f64 {
        ledger.hours.get(HOUR).copied().unwrap_or_default()
    }

    /// An empty scratch folder for `test`, and the ledger's path in it.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rt-share-{test}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("the scratch folder can be made");
        dir.join(LEDGER_FILE)
    }

    fn file_json(path: &std::path::Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).expect("the ledger can be read"))
            .expect("the ledger is JSON")
    }

    #[test]
    fn a_first_reading_is_a_baseline() {
        let mut ledger = Ledger::default();

        let changed = ledger.record(&[reading("1", 40.0, at(RESET), 200.0)], at(NOW));

        assert!(changed, "the reading is kept as the account's last");
        assert!(ledger.hours.is_empty(), "{:?}", ledger.hours);
        assert_eq!(ledger.accounts["1"].pct, 40.0);
    }

    #[test]
    fn a_rise_in_the_same_window_is_priced() {
        let ledger = after((10.0, at(RESET)), (15.0, at(RESET)));

        let usd = hour_of(&ledger);
        assert!(
            (usd - 5.0 / 100.0 * 200.0 * 7.0 / 30.0).abs() < 1e-9,
            "{usd}"
        );
    }

    #[test]
    fn a_rise_with_an_identity_is_kept_under_it_too() {
        let as_a = |pct: f64| ShareReading {
            identity: "id-a",
            ..reading("1", pct, at(RESET), 200.0)
        };
        let mut ledger = Ledger::default();
        ledger.record(&[as_a(10.0)], at(NOW));
        ledger.record(&[as_a(15.0)], at(NOW));

        let usd = hour_of(&ledger);
        assert!((usd - priced(5.0, 200.0)).abs() < 1e-9, "{usd}");
        assert_eq!(ledger.identity_hours[HOUR]["id-a"], usd);
    }

    #[test]
    fn a_rise_with_no_identity_goes_only_to_the_hour_total() {
        let ledger = after((10.0, at(RESET)), (15.0, at(RESET)));

        assert!(hour_of(&ledger) > 0.0, "{:?}", ledger.hours);
        assert!(
            ledger.identity_hours.is_empty(),
            "{:?}",
            ledger.identity_hours
        );
    }

    #[test]
    fn prune_drops_old_identity_hours_with_their_hour() {
        let now = at(NOW);
        let old = (now - SignedDuration::from_hours(401 * 24)).to_string();
        let kept = (now - SignedDuration::from_hours(399 * 24)).to_string();
        let part = |usd: f64| [("id-a".to_owned(), usd)].into_iter().collect();
        let mut ledger = Ledger {
            hours: [(old.clone(), 1.0), (kept.clone(), 2.0)]
                .into_iter()
                .collect(),
            identity_hours: [(old.clone(), part(1.0)), (kept.clone(), part(2.0))]
                .into_iter()
                .collect(),
            ..Ledger::default()
        };

        ledger.prune(now);

        assert!(!ledger.hours.contains_key(&old), "{:?}", ledger.hours);
        assert!(
            !ledger.identity_hours.contains_key(&old),
            "{:?}",
            ledger.identity_hours
        );
        assert_eq!(ledger.identity_hours[&kept]["id-a"], 2.0);
    }

    #[test]
    fn a_ledger_written_before_identities_still_reads() {
        let path = scratch("before-identities");
        let hour = "2026-12-01T10:00:00Z";
        std::fs::write(
            &path,
            r#"{"schemaVersion":1,"accounts":{},"hours":{"2026-12-01T10:00:00Z":1.5}}"#,
        )
        .expect("the older ledger is written");

        let read = read_ledger(&path).expect("the older ledger reads");

        assert_eq!(read.hours.get(hour).copied(), Some(1.5), "{:?}", read.hours);
        assert!(read.identity_hours.is_empty(), "{:?}", read.identity_hours);

        record_poll(&path, &[reading("1", 10.0, at(RESET), 200.0)], at(NOW))
            .expect("the poll records on the older ledger");

        assert_eq!(file_json(&path)["hours"][hour], json!(1.5));
        let dir = path.parent().expect("the ledger has a folder");
        let aside: Vec<String> = std::fs::read_dir(dir)
            .expect("the folder lists")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("share-ledger.broken-"))
            .collect();
        assert!(
            aside.is_empty(),
            "the older ledger was set aside: {aside:?}"
        );
    }

    #[test]
    fn a_fall_in_the_same_window_adds_nothing() {
        let ledger = after((15.0, at(RESET)), (10.0, at(RESET)));

        assert!(ledger.hours.is_empty(), "{:?}", ledger.hours);
        assert_eq!(
            ledger.accounts["1"].pct, 10.0,
            "the fall is the new last reading"
        );
    }

    #[test]
    fn a_reset_counts_the_whole_new_pct() {
        let next = at(RESET) + SignedDuration::from_hours(7 * 24);
        let ledger = after((30.0, at(RESET)), (4.0, next));

        let usd = hour_of(&ledger);
        assert!((usd - priced(4.0, 200.0)).abs() < 1e-9, "{usd}");
    }

    #[test]
    fn resets_within_a_minute_are_the_same_window() {
        let moved = at(RESET) + SignedDuration::from_secs(59);
        let same = after((10.0, at(RESET)), (15.0, moved));
        let past = at(RESET) + SignedDuration::from_secs(61);
        let reset = after((10.0, at(RESET)), (15.0, past));

        let usd = hour_of(&same);
        assert!((usd - priced(5.0, 200.0)).abs() < 1e-9, "59 s apart: {usd}");
        let usd = hour_of(&reset);
        assert!(
            (usd - priced(15.0, 200.0)).abs() < 1e-9,
            "61 s apart: {usd}"
        );
    }

    #[test]
    fn two_accounts_rising_in_one_hour_add_up() {
        let mut ledger = Ledger::default();
        ledger.record(
            &[
                reading("1", 10.0, at(RESET), 200.0),
                reading("2", 20.0, at(RESET), 100.0),
            ],
            at(NOW),
        );
        ledger.record(
            &[
                reading("1", 15.0, at(RESET), 200.0),
                reading("2", 30.0, at(RESET), 100.0),
            ],
            at(NOW),
        );

        let usd = hour_of(&ledger);
        let expected = priced(5.0, 200.0) + priced(10.0, 100.0);
        assert!((usd - expected).abs() < 1e-9, "{usd} != {expected}");
        assert_eq!(ledger.hours.len(), 1, "{:?}", ledger.hours);
    }

    #[test]
    fn price_tiers_from_the_saved_credential() {
        let oauth = |fields: serde_json::Value| {
            let mut block = json!({"accessToken": "secret", "refreshToken": "secret"});
            if let (Some(block), Some(fields)) = (block.as_object_mut(), fields.as_object()) {
                block.extend(fields.clone());
            }
            json!({"claudeAiOauth": block}).to_string()
        };
        let rows: [(&str, Option<String>, f64); 8] = [
            (
                "20x",
                Some(oauth(
                    json!({"rateLimitTier": "default_claude_max_20x", "subscriptionType": "max"}),
                )),
                200.0,
            ),
            (
                "5x",
                Some(oauth(
                    json!({"rateLimitTier": "default_claude_max_5x", "subscriptionType": "max"}),
                )),
                100.0,
            ),
            (
                "pro, no tier",
                Some(oauth(json!({"subscriptionType": "pro"}))),
                20.0,
            ),
            (
                "pro, default_claude_ai tier",
                Some(oauth(
                    json!({"rateLimitTier": "default_claude_ai", "subscriptionType": "pro"}),
                )),
                20.0,
            ),
            (
                "max alone",
                Some(oauth(json!({"subscriptionType": "max"}))),
                200.0,
            ),
            ("no plan fields", Some(oauth(json!({}))), 200.0),
            ("no credential", None, 200.0),
            ("unreadable", Some("not json".to_owned()), 200.0),
        ];
        for (name, credential, price) in rows {
            assert_eq!(monthly_price(credential.as_deref()), price, "{name}");
        }
    }

    #[test]
    fn the_ledger_round_trips() {
        let path = scratch("round_trips");

        record_poll(&path, &[reading("1", 10.0, at(RESET), 100.0)], at(NOW))
            .expect("the baseline is written");
        let wrote = record_poll(&path, &[reading("1", 16.0, at(RESET), 100.0)], at(NOW))
            .expect("the rise is written");

        assert!(wrote);
        assert_eq!(
            file_json(&path),
            json!({
                "schemaVersion": 1,
                "accounts": {"1": {"pct": 16.0, "resetsAt": RESET, "priceUsd": 100.0}},
                "hours": {HOUR: priced(6.0, 100.0)},
            })
        );
        let read: Ledger = serde_json::from_value(file_json(&path)).expect("the file reads back");
        assert_eq!(read.accounts["1"].price_usd, 100.0);
    }

    #[test]
    fn a_corrupt_ledger_is_set_aside_and_restarted() {
        let path = scratch("corrupt");
        std::fs::write(&path, b"{ not json").expect("the corrupt file is written");

        let wrote = record_poll(&path, &[reading("1", 10.0, at(RESET), 200.0)], at(NOW))
            .expect("the fresh ledger is written");

        assert!(wrote);
        let aside =
            path.with_file_name(format!("share-ledger.broken-{}.json", at(NOW).as_second()));
        assert_eq!(
            std::fs::read(&aside).expect("the corrupt file was renamed aside"),
            b"{ not json"
        );
        let fresh = file_json(&path);
        assert_eq!(fresh["hours"], json!({}), "{fresh}");
        assert_eq!(fresh["accounts"]["1"]["pct"], json!(10.0), "{fresh}");
    }

    #[test]
    fn hours_older_than_400_days_are_dropped() {
        let path = scratch("old_hours");
        let now = at(NOW);
        let old = (now - SignedDuration::from_hours(401 * 24)).to_string();
        let kept = (now - SignedDuration::from_hours(399 * 24)).to_string();
        let seeded = json!({
            "schemaVersion": 1,
            "accounts": {"1": {"pct": 10.0, "resetsAt": RESET, "priceUsd": 200.0}},
            "hours": {old.clone(): 1.0, kept.clone(): 2.0},
        });
        std::fs::write(&path, seeded.to_string()).expect("the ledger is seeded");

        record_poll(&path, &[reading("1", 12.0, at(RESET), 200.0)], now)
            .expect("the rise is written");

        let hours = file_json(&path)["hours"].clone();
        assert!(hours.get(&old).is_none(), "{hours}");
        assert_eq!(hours[&kept], json!(2.0), "{hours}");
        assert!(hours.get(HOUR).is_some(), "{hours}");
    }

    #[test]
    fn an_unchanged_poll_writes_nothing() {
        let path = scratch("unchanged");
        let same = [reading("1", 10.0, at(RESET), 200.0)];
        record_poll(&path, &same, at(NOW)).expect("the baseline is written");
        // The same content in another layout: a write would put it back compact.
        let pretty =
            serde_json::to_string_pretty(&file_json(&path)).expect("the ledger re-serializes");
        std::fs::write(&path, &pretty).expect("the pretty copy is written");

        let wrote = record_poll(&path, &same, at(NOW) + SignedDuration::from_mins(5))
            .expect("the unchanged poll runs");

        assert!(!wrote);
        assert_eq!(
            std::fs::read_to_string(&path).expect("the ledger reads"),
            pretty
        );
    }

    #[test]
    fn the_ledger_reads_back_hours_and_prices() {
        let path = scratch("read-back");
        let first = [
            reading("1", 10.0, at(RESET), 200.0),
            reading("2", 20.0, at(RESET), 100.0),
        ];
        record_poll(&path, &first, at(NOW)).expect("the baselines are written");
        record_poll(&path, &[reading("1", 15.0, at(RESET), 200.0)], at(NOW))
            .expect("the rise is written");

        let ledger = read_ledger(&path).expect("the ledger reads");

        assert_eq!(ledger.hours.len(), 1, "{:?}", ledger.hours);
        let usd = ledger.hours.get(HOUR).copied().unwrap_or_default();
        assert!((usd - priced(5.0, 200.0)).abs() < 1e-9, "{usd}");
        assert_eq!(
            ledger.accounts,
            vec![
                AccountPrice {
                    key: "1".to_owned(),
                    price_usd: 200.0,
                    identity: String::new(),
                },
                AccountPrice {
                    key: "2".to_owned(),
                    price_usd: 100.0,
                    identity: String::new(),
                },
            ]
        );
    }

    #[test]
    fn a_missing_ledger_reads_empty() {
        let path = scratch("missing");

        let ledger = read_ledger(&path).expect("a missing ledger reads");

        assert_eq!(ledger, ShareLedger::default());
    }

    #[test]
    fn a_corrupt_ledger_is_an_error_and_is_not_renamed() {
        let path = scratch("corrupt-read");
        std::fs::write(&path, b"{ not json").expect("the corrupt ledger is written");

        let read = read_ledger(&path);

        assert!(read.is_err(), "{read:?}");
        assert_eq!(
            std::fs::read(&path).expect("the ledger is still there"),
            b"{ not json"
        );
        let dir = path.parent().expect("the ledger has a folder");
        let names: Vec<String> = std::fs::read_dir(dir)
            .expect("the folder lists")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![LEDGER_FILE.to_owned()], "nothing is set aside");
    }
}
