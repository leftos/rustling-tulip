//! The dispatch tool's run log, `runs.jsonl` beside its live-run folder:
//! one JSON object per finished run. The costs report counts the runs at the
//! provider that bills by the token as their own column.
//!
//! A line is kept when its `backend` starts with `deepseek` and its
//! `cost_usd` is a finite number above zero; its stamp's first 15
//! characters (`YYYYMMDD-HHMMSS`) are the run's local start time. A line
//! that does not parse is skipped. A missing or null `repo` reads as empty.
//! Lines are one run when they share a `run_dir`, else a stamp and a
//! `session_id`, else a stamp: runs started in the same second share a stamp.
//! The last kept line of a run wins.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use agent_api::accounts::{DispatchSpend, SpendRun};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use serde::Deserialize;

/// The provider's name the costs report shows.
const LABEL: &str = "DeepSeek";
/// The run log's file name, beside the live-run folder.
const RUNS_FILE: &str = "runs.jsonl";
/// What a kept line's `backend` starts with.
const BACKEND_PREFIX: &str = "deepseek";
/// The stamp's local start time: `YYYYMMDD-HHMMSS`.
const STAMP_START: usize = 15;

/// The run log beside the live-run folder `live`.
pub(super) fn runs_file(live: &Path) -> Option<PathBuf> {
    live.parent().map(|dir| dir.join(RUNS_FILE))
}

/// No runs, with the provider's label.
pub(super) fn empty() -> DispatchSpend {
    DispatchSpend {
        label: Some(LABEL.to_owned()),
        runs: Vec::new(),
    }
}

/// The spend in the run log beside the live-run folder `live`; none, with no
/// label, without a folder.
pub(super) fn spend_beside<Tz: TimeZone>(
    live: Option<&Path>,
    tz: &Tz,
) -> io::Result<DispatchSpend> {
    let Some(path) = live.and_then(runs_file) else {
        return Ok(DispatchSpend::default());
    };
    read(&path, tz)
}

/// Every kept run in the log at `path`, its stamp read in `tz`, one per run
/// in the order each run first appears. A missing file is no run.
pub(super) fn read<Tz: TimeZone>(path: &Path, tz: &Tz) -> io::Result<DispatchSpend> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(empty()),
        Err(error) => return Err(error),
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut spend = empty();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (key, run) in text.lines().filter_map(|line| run_of(line, tz)) {
        if let Some(slot) = index.get(&key).and_then(|&at| spend.runs.get_mut(at)) {
            *slot = run;
        } else {
            index.insert(key, spend.runs.len());
            spend.runs.push(run);
        }
    }
    Ok(spend)
}

/// The fields of a run log line the costs read.
#[derive(Deserialize)]
struct Line {
    stamp: String,
    #[serde(default)]
    repo: Option<String>,
    backend: String,
    cost_usd: Option<f64>,
    #[serde(default)]
    run_dir: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
}

impl Line {
    /// What tells this run from another: its `run_dir`, else its stamp and
    /// `session_id`, else its stamp; an empty field counts as absent.
    fn key(&self) -> String {
        let present = |field: &Option<String>| field.clone().filter(|value| !value.is_empty());
        match (present(&self.run_dir), present(&self.session_id)) {
            (Some(run_dir), _) => format!("dir:{run_dir}"),
            (None, Some(session)) => format!("session:{}:{session}", self.stamp),
            (None, None) => format!("stamp:{}", self.stamp),
        }
    }
}

/// The run one log line holds, with its key ([`Line::key`]), when the line
/// parses, names a `deepseek` backend and a cost above zero.
fn run_of<Tz: TimeZone>(line: &str, tz: &Tz) -> Option<(String, SpendRun)> {
    let line: Line = serde_json::from_str(line).ok()?;
    if !line.backend.starts_with(BACKEND_PREFIX) {
        return None;
    }
    let usd = line.cost_usd.filter(|usd| usd.is_finite() && *usd > 0.0)?;
    let at = start_of(&line.stamp, tz)?;
    Some((
        line.key(),
        SpendRun {
            repo: line.repo.unwrap_or_default(),
            at,
            usd,
        },
    ))
}

/// When the run with `stamp` started: its first 15 characters as a local
/// time in `tz`, the earlier of two when the time repeats; `None` when they
/// are no time, or a time the zone skips.
fn start_of<Tz: TimeZone>(stamp: &str, tz: &Tz) -> Option<DateTime<Utc>> {
    let local = NaiveDateTime::parse_from_str(stamp.get(..STAMP_START)?, "%Y%m%d-%H%M%S").ok()?;
    tz.from_local_datetime(&local)
        .earliest()
        .map(|at| at.with_timezone(&Utc))
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test that cannot set up its files must fail loudly"
)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    /// A scratch run log holding `lines`, removed on drop.
    struct Log {
        path: PathBuf,
    }

    impl Log {
        fn new(lines: &[&str]) -> Self {
            let path = std::env::temp_dir()
                .join(format!("rt-dispatch-spend-{}.jsonl", uuid::Uuid::new_v4()));
            let mut text = lines.join("\n");
            text.push('\n');
            fs::write(&path, text).expect("the scratch run log is written");
            Self { path }
        }
    }

    impl Drop for Log {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    /// Pacific standard time: a local stamp is 8 hours behind UTC.
    fn tz() -> FixedOffset {
        FixedOffset::west_opt(8 * 3600).expect("the offset is valid")
    }

    fn line(stamp: &str, repo: &str, backend: &str, cost: &str) -> String {
        format!(
            r#"{{"stamp": "{stamp}", "repo": "{repo}", "backend": "{backend}", "cost_usd": {cost}, "status": "done"}}"#
        )
    }

    fn runs(lines: &[String]) -> DispatchSpend {
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let log = Log::new(&lines);
        read(&log.path, &tz()).expect("the run log reads")
    }

    fn utc(text: &str) -> DateTime<Utc> {
        text.parse().expect("the test's time parses")
    }

    /// A scratch `dispatch` folder holding `live` and a `runs.jsonl` of
    /// `lines`, removed on drop.
    struct Home {
        dir: PathBuf,
    }

    impl Home {
        fn new(lines: &[String]) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rt-dispatch-home-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(dir.join("live")).expect("the live folder is made");
            let mut text = lines.join("\n");
            text.push('\n');
            fs::write(dir.join("runs.jsonl"), text).expect("the run log is written");
            Self { dir }
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// A line of a run with its own `run_dir` and `session_id`, either left
    /// out when empty.
    fn run_line(stamp: &str, repo: &str, run_dir: &str, session: &str, cost: &str) -> String {
        let mut fields = vec![
            format!(r#""stamp": "{stamp}""#),
            format!(r#""repo": "{repo}""#),
            r#""backend": "deepseek-flash""#.to_owned(),
            format!(r#""cost_usd": {cost}"#),
        ];
        if !run_dir.is_empty() {
            fields.push(format!(r#""run_dir": "{run_dir}""#));
        }
        if !session.is_empty() {
            fields.push(format!(r#""session_id": "{session}""#));
        }
        format!("{{{}}}", fields.join(", "))
    }

    fn repo_usd(spend: &DispatchSpend) -> Vec<(&str, f64)> {
        spend
            .runs
            .iter()
            .map(|run| (run.repo.as_str(), run.usd))
            .collect()
    }

    #[test]
    fn dispatch_spend_reads_the_log_beside_the_given_live_folder() {
        let home = Home::new(&[line(
            "20261202-100000-deepseek-flash",
            "yaat",
            "deepseek-flash",
            "0.4",
        )]);

        let spend = spend_beside(Some(&home.dir.join("live")), &tz()).expect("the log reads");

        assert_eq!(spend.label.as_deref(), Some("DeepSeek"));
        assert_eq!(repo_usd(&spend), [("yaat", 0.4)]);
    }

    #[test]
    fn no_live_folder_gives_no_label_and_no_runs() {
        let spend = spend_beside(None, &tz()).expect("no folder is no error");

        assert_eq!(spend, DispatchSpend::default());
    }

    #[test]
    fn parallel_runs_sharing_a_stamp_both_count() {
        let stamp = "20261202-100000-deepseek-flash";
        let spend = runs(&[
            run_line(stamp, "yaat", "D:/runs/a", "s1", "0.1"),
            run_line(stamp, "tulip", "D:/runs/b", "s2", "0.2"),
            run_line(stamp, "yaat", "D:/runs/a", "s1", "0.3"),
            run_line(stamp, "ops", "", "s3", "0.4"),
            run_line(stamp, "ops", "", "s4", "0.5"),
            run_line(stamp, "ops", "", "s4", "0.6"),
        ]);

        assert_eq!(
            repo_usd(&spend),
            [("yaat", 0.3), ("tulip", 0.2), ("ops", 0.4), ("ops", 0.6)]
        );
    }

    #[test]
    fn a_run_without_a_repo_counts_as_not_matched() {
        let spend = runs(&[
            r#"{"stamp": "20261202-100000-a", "backend": "deepseek-flash", "cost_usd": 0.25}"#
                .to_owned(),
            r#"{"stamp": "20261202-100001-b", "repo": null, "backend": "deepseek-flash", "cost_usd": 0.5}"#
                .to_owned(),
        ]);

        assert_eq!(repo_usd(&spend), [("", 0.25), ("", 0.5)]);
    }

    #[test]
    fn keeps_deepseek_lines() {
        let spend = runs(&[
            line(
                "20261202-191958-deepseek-flash",
                "yaat",
                "deepseek-flash",
                "0.222029",
            ),
            line(
                "20261201-080000-deepseek-pro-resume",
                "tulip",
                "deepseek-pro",
                "1.5",
            ),
        ]);

        assert_eq!(spend.label.as_deref(), Some("DeepSeek"));
        assert_eq!(
            spend.runs,
            [
                SpendRun {
                    repo: "yaat".to_owned(),
                    at: utc("2026-12-03T03:19:58Z"),
                    usd: 0.222_029,
                },
                SpendRun {
                    repo: "tulip".to_owned(),
                    at: utc("2026-12-01T16:00:00Z"),
                    usd: 1.5,
                },
            ]
        );
    }

    #[test]
    fn skips_other_backends() {
        let spend = runs(&[
            line("20261202-100000-opus", "yaat", "claude-opus", "3.0"),
            line("20261202-110000-x", "yaat", "", "2.0"),
            r#"{"stamp": "20261202-120000-x", "repo": "yaat", "cost_usd": 2.0}"#.to_owned(),
            line(
                "20261202-130000-deepseek-flash",
                "yaat",
                "deepseek-flash",
                "0.5",
            ),
        ]);

        let repos: Vec<f64> = spend.runs.iter().map(|run| run.usd).collect();
        assert_eq!(repos, [0.5]);
    }

    #[test]
    fn skips_zero_or_missing_cost() {
        let spend = runs(&[
            line("20261202-100000-a", "yaat", "deepseek-flash", "0"),
            line("20261202-100001-b", "yaat", "deepseek-flash", "null"),
            line("20261202-100002-c", "yaat", "deepseek-flash", "-1.0"),
            r#"{"stamp": "20261202-100003-d", "repo": "yaat", "backend": "deepseek-flash"}"#
                .to_owned(),
            line("20261202-100004-e", "yaat", "deepseek-flash", "0.25"),
        ]);

        let usd: Vec<f64> = spend.runs.iter().map(|run| run.usd).collect();
        assert_eq!(usd, [0.25]);
    }

    #[test]
    fn dedupes_by_stamp_last_wins() {
        let spend = runs(&[
            line(
                "20261202-100000-deepseek-flash",
                "yaat",
                "deepseek-flash",
                "0.1",
            ),
            line(
                "20261202-110000-deepseek-flash",
                "tulip",
                "deepseek-flash",
                "0.7",
            ),
            line(
                "20261202-100000-deepseek-flash",
                "yaat",
                "deepseek-flash",
                "0.4",
            ),
        ]);

        let runs: Vec<(&str, f64)> = spend
            .runs
            .iter()
            .map(|run| (run.repo.as_str(), run.usd))
            .collect();
        assert_eq!(runs, [("yaat", 0.4), ("tulip", 0.7)]);
    }

    #[test]
    fn skips_a_bad_line() {
        let spend = runs(&[
            "not json".to_owned(),
            line("2026120", "yaat", "deepseek-flash", "0.3"),
            line("20261340-250000-x", "yaat", "deepseek-flash", "0.3"),
            r#"{"repo": "yaat", "backend": "deepseek-flash", "cost_usd": 0.3}"#.to_owned(),
            String::new(),
            line(
                "20261202-100000-deepseek-flash",
                "yaat",
                "deepseek-flash",
                "0.6",
            ),
        ]);

        let usd: Vec<f64> = spend.runs.iter().map(|run| run.usd).collect();
        assert_eq!(usd, [0.6]);
    }

    #[test]
    fn a_missing_file_is_empty() {
        let path = std::env::temp_dir().join(format!(
            "rt-dispatch-spend-missing-{}.jsonl",
            uuid::Uuid::new_v4()
        ));

        let spend = read(&path, &tz()).expect("a missing log is no error");

        assert_eq!(spend.label.as_deref(), Some("DeepSeek"));
        assert!(spend.runs.is_empty(), "{:?}", spend.runs);
    }
}
