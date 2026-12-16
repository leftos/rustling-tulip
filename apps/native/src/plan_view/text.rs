//! The Plan board's words and small rules: which state shows in place of the
//! columns, the sync line, ages, the priority mark, a blocked card's reason
//! and a pill's pick. Plain Rust with unit tests; [`super`] only renders it.

use chrono::{DateTime, Utc};
use protocol::{PlanProblem, PlanWait};

use crate::plan::{PlanFilter, PlanStatus};

/// What the tab says while no board has arrived.
pub(super) const LOADING_TEXT: &str = "Loading the plan…";
/// What the tab says on a daemon that does not list the board.
pub(super) const UNSUPPORTED_TEXT: &str =
    "This host's daemon does not serve the Plan board. Update it to see the plan.";
/// What the tab says when the filter hides every issue of the board.
pub(super) const NO_MATCH_TEXT: &str = "No issues match these filters";
/// What stands for a failed read's error when the daemon gave none.
const UNKNOWN_ERROR: &str = "the last read failed";
/// How many blockers a card names, and how many sessions it lists.
pub(super) const LISTED: usize = 3;

/// What the tab draws under its header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Body {
    /// The connected daemon does not serve the board.
    Unsupported,
    /// No board has arrived.
    Loading,
    /// The host has no board, for this reason.
    Problem(PlanProblem),
    /// The first read failed, with this whole line.
    Failed(String),
    /// The filter hides every issue of a board that has some.
    NoMatch,
    /// The four columns.
    Columns,
}

/// The body for `status` on a daemon that lists the board (`supported`),
/// whose board holds `all` issues in its columns, `shown` of them after the
/// filter.
pub(super) fn body(supported: bool, status: PlanStatus, all: usize, shown: usize) -> Body {
    if !supported {
        return Body::Unsupported;
    }
    match status {
        PlanStatus::Loading => Body::Loading,
        PlanStatus::Problem(problem) => Body::Problem(problem),
        PlanStatus::Stale {
            fetched_at: None,
            error,
        } => Body::Failed(format!(
            "The plan could not be read: {}",
            error.as_deref().unwrap_or(UNKNOWN_ERROR)
        )),
        PlanStatus::Stale { .. } | PlanStatus::Fresh { .. } if all > 0 && shown == 0 => {
            Body::NoMatch
        }
        PlanStatus::Stale { .. } | PlanStatus::Fresh { .. } => Body::Columns,
    }
}

/// Why there is no board, as the tab words it.
pub(super) fn problem_text(problem: &PlanProblem) -> &'static str {
    match problem {
        PlanProblem::NoKey => "This host has no Linear API key. Add one in Settings › Linear.",
        PlanProblem::KeyRejected => {
            "Linear refused this host's API key. Check it in Settings › Linear."
        }
        PlanProblem::Off => "Linear is off on this host. Turn it on in Settings › Linear.",
        PlanProblem::Offline => "This daemon runs offline, so it does not read Linear.",
        PlanProblem::NoTeams => "No repo on this host has a Linear team.",
        PlanProblem::Unknown => "This host cannot read its Linear board.",
    }
}

/// Whether the Linear settings page can mend `problem`.
pub(super) fn offers_settings(problem: &PlanProblem) -> bool {
    matches!(
        problem,
        PlanProblem::NoKey | PlanProblem::KeyRejected | PlanProblem::Off
    )
}

/// The whole minutes, hours or days `at` lies before `now`, the greatest
/// unit that fits; `None` under a minute and for a time ahead of the clock.
fn age(at: DateTime<Utc>, now: DateTime<Utc>) -> Option<String> {
    let passed = now - at;
    if passed.num_minutes() < 1 {
        None
    } else if passed.num_hours() < 1 {
        Some(format!("{}m", passed.num_minutes()))
    } else if passed.num_days() < 1 {
        Some(format!("{}h", passed.num_hours()))
    } else {
        Some(format!("{}d", passed.num_days()))
    }
}

/// How long ago `at` was at `now`: "just now" under a minute.
pub(super) fn ago(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    age(at, now).map_or_else(|| "just now".to_owned(), |age| format!("{age} ago"))
}

/// How old a kept copy read at `at` is at `now`.
pub(super) fn old(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let age = age(at, now);
    format!("{} old", age.as_deref().unwrap_or("under 1m"))
}

/// The Backlog chip's words, with the count once it is known.
pub(super) fn backlog_label(count: Option<usize>) -> String {
    count.map_or_else(|| "Backlog".to_owned(), |count| format!("Backlog {count}"))
}

/// The header's line on the last read: its text, and whether that read is a
/// kept copy after a failed one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SyncLine {
    pub(super) text: String,
    pub(super) stale: bool,
}

/// The sync line for `status` at `now`; `None` while nothing was read.
pub(super) fn sync_line(status: &PlanStatus, now: DateTime<Utc>) -> Option<SyncLine> {
    match status {
        PlanStatus::Fresh { fetched_at } => Some(SyncLine {
            text: format!("Linear · {}", ago(*fetched_at, now)),
            stale: false,
        }),
        PlanStatus::Stale {
            fetched_at: Some(at),
            error,
        } => Some(SyncLine {
            text: format!(
                "Linear · {} · {}",
                ago(*at, now),
                error.as_deref().unwrap_or(UNKNOWN_ERROR)
            ),
            stale: true,
        }),
        _ => None,
    }
}

/// How a card marks its issue's priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PriorityMark {
    Urgent,
    /// Three bars, this many lit.
    Bars(u8),
}

/// The mark of Linear's `priority`: 1 is Urgent, 2 to 4 High to Low; none
/// for 0 and for a number Linear does not use.
pub(super) fn priority_mark(priority: u8) -> Option<PriorityMark> {
    match priority {
        1 => Some(PriorityMark::Urgent),
        2..=4 => Some(PriorityMark::Bars(5 - priority)),
        _ => None,
    }
}

/// Why a Blocked card waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WaitLine {
    /// The issues that block it, as a whole line.
    Blockers(String),
    /// Its waiting note.
    Note(String),
}

/// The reason on a Blocked card: its blockers, else its note, else none.
pub(super) fn wait_line(wait: Option<&PlanWait>) -> Option<WaitLine> {
    let wait = wait?;
    if wait.blockers.is_empty() {
        let note = wait.note.as_deref()?.trim();
        return (!note.is_empty()).then(|| WaitLine::Note(note.to_owned()));
    }
    let named: Vec<&str> = wait
        .blockers
        .iter()
        .take(LISTED)
        .map(|blocker| blocker.identifier.as_str())
        .collect();
    let mut line = format!("Waits on {}", named.join(", "));
    if let Some(more) = more_text(wait.blockers.len()) {
        line.push_str(", ");
        line.push_str(&more);
    }
    Some(WaitLine::Blockers(line))
}

/// "+{n}" for the items of `total` past the [`LISTED`] ones named.
pub(super) fn more_text(total: usize) -> Option<String> {
    (total > LISTED).then(|| format!("+{}", total - LISTED))
}

/// `filter` after a click on `repo`'s pill: picked, or All again when it
/// was picked already.
pub(super) fn picked(filter: &PlanFilter, repo: &str) -> PlanFilter {
    let again = filter.repo.as_deref() == Some(repo);
    PlanFilter {
        repo: (!again).then(|| repo.to_owned()),
        active_only: filter.active_only,
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use chrono::TimeDelta;
    use protocol::PlanIssueRef;

    use super::*;

    fn now() -> DateTime<Utc> {
        "2026-11-18T09:30:00Z".parse().expect("a valid time")
    }

    fn stale(minutes: Option<i64>, error: Option<&str>) -> PlanStatus {
        PlanStatus::Stale {
            fetched_at: minutes.map(|m| now() - TimeDelta::minutes(m)),
            error: error.map(str::to_owned),
        }
    }

    fn fresh() -> PlanStatus {
        PlanStatus::Fresh { fetched_at: now() }
    }

    fn wait(blockers: &[&str], note: Option<&str>) -> PlanWait {
        PlanWait {
            blockers: blockers
                .iter()
                .map(|id| PlanIssueRef {
                    identifier: (*id).to_owned(),
                    title: String::new(),
                    url: None,
                    column: None,
                })
                .collect(),
            note: note.map(str::to_owned),
            noted_at: None,
        }
    }

    #[test]
    fn the_body_follows_the_status_and_an_empty_filter() {
        assert_eq!(body(false, fresh(), 3, 3), Body::Unsupported);
        assert_eq!(body(true, PlanStatus::Loading, 0, 0), Body::Loading);
        assert_eq!(
            body(true, PlanStatus::Problem(PlanProblem::Off), 3, 0),
            Body::Problem(PlanProblem::Off)
        );
        assert_eq!(
            body(true, stale(None, Some("timed out")), 0, 0),
            Body::Failed("The plan could not be read: timed out".to_owned())
        );
        assert_eq!(
            body(true, stale(None, None), 0, 0),
            Body::Failed("The plan could not be read: the last read failed".to_owned())
        );
        assert_eq!(body(true, stale(Some(1), None), 3, 1), Body::Columns);
        assert_eq!(body(true, stale(Some(1), None), 3, 0), Body::NoMatch);
        assert_eq!(body(true, fresh(), 3, 0), Body::NoMatch);
        assert_eq!(body(true, fresh(), 0, 0), Body::Columns, "an empty board");
    }

    #[test]
    fn only_a_key_or_switch_problem_offers_the_settings() {
        for (problem, offered) in [
            (PlanProblem::NoKey, true),
            (PlanProblem::KeyRejected, true),
            (PlanProblem::Off, true),
            (PlanProblem::Offline, false),
            (PlanProblem::NoTeams, false),
            (PlanProblem::Unknown, false),
        ] {
            assert_eq!(offers_settings(&problem), offered, "{problem:?}");
            let names_page = problem_text(&problem).contains("Settings › Linear");
            assert_eq!(names_page, offered, "{problem:?}");
        }
    }

    #[test]
    fn ages_read_just_now_then_minutes_hours_and_days() {
        for (seconds, text) in [
            (-30, "just now"),
            (59, "just now"),
            (60, "1m ago"),
            (3_600, "1h ago"),
            (3_900, "1h ago"),
            (86_399, "23h ago"),
            (86_400, "1d ago"),
            (300_000, "3d ago"),
        ] {
            assert_eq!(ago(now() - TimeDelta::seconds(seconds), now()), text);
        }
    }

    #[test]
    fn a_kept_copy_says_how_old_it_is() {
        for (seconds, text) in [(20, "under 1m old"), (1_500, "25m old"), (8_000, "2h old")] {
            assert_eq!(old(now() - TimeDelta::seconds(seconds), now()), text);
        }
    }

    #[test]
    fn the_backlog_chip_counts_only_when_the_count_is_known() {
        assert_eq!(backlog_label(None), "Backlog");
        assert_eq!(backlog_label(Some(0)), "Backlog 0");
    }

    #[test]
    fn the_sync_line_says_the_age_and_a_stale_boards_error() {
        let line = |text: &str, stale| {
            Some(SyncLine {
                text: text.to_owned(),
                stale,
            })
        };
        assert_eq!(sync_line(&fresh(), now()), line("Linear · just now", false));
        assert_eq!(
            sync_line(&stale(Some(12), Some("HTTP 500")), now()),
            line("Linear · 12m ago · HTTP 500", true)
        );
        assert_eq!(
            sync_line(&stale(Some(12), None), now()),
            line("Linear · 12m ago · the last read failed", true)
        );
        assert_eq!(sync_line(&stale(None, Some("HTTP 500")), now()), None);
        assert_eq!(sync_line(&PlanStatus::Loading, now()), None);
        let problem = PlanStatus::Problem(PlanProblem::Off);
        assert_eq!(sync_line(&problem, now()), None);
    }

    #[test]
    fn linears_priorities_count_down_from_urgent() {
        let marks: Vec<_> = (0..=5).map(priority_mark).collect();
        assert_eq!(
            marks,
            [
                None,
                Some(PriorityMark::Urgent),
                Some(PriorityMark::Bars(3)),
                Some(PriorityMark::Bars(2)),
                Some(PriorityMark::Bars(1)),
                None,
            ]
        );
    }

    #[test]
    fn a_blocked_card_names_three_blockers_else_its_note() {
        let blockers = |text: &str| Some(WaitLine::Blockers(text.to_owned()));
        assert_eq!(
            wait_line(Some(&wait(&["RT-12", "RT-13"], Some("a note")))),
            blockers("Waits on RT-12, RT-13")
        );
        assert_eq!(
            wait_line(Some(&wait(&["A-1", "A-2", "A-3"], None))),
            blockers("Waits on A-1, A-2, A-3")
        );
        assert_eq!(
            wait_line(Some(&wait(&["A-1", "A-2", "A-3", "A-4", "A-5"], None))),
            blockers("Waits on A-1, A-2, A-3, +2")
        );
        assert_eq!(
            wait_line(Some(&wait(&[], Some(" the design ")))),
            Some(WaitLine::Note("the design".to_owned()))
        );
        assert_eq!(wait_line(Some(&wait(&[], Some(" ")))), None);
        assert_eq!(wait_line(Some(&wait(&[], None))), None);
        assert_eq!(wait_line(None), None);
    }

    #[test]
    fn a_second_pick_of_a_pill_goes_back_to_all() {
        let all = PlanFilter {
            repo: None,
            active_only: true,
        };
        let a = picked(&all, "a");
        assert_eq!((a.repo.as_deref(), a.active_only), (Some("a"), true));
        assert_eq!(picked(&a, "b").repo.as_deref(), Some("b"));
        assert_eq!(picked(&a, "a"), all);
    }
}
