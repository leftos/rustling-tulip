//! What the Gates panel says of a builder's pool and of one run: the text
//! and the figures its view chooses between.

use chrono::{DateTime, Utc};
use protocol::{
    GateBehind, GateBuilderHold, GateBuilderPool, GateBuilderSlots, GateExpected, GateFellBack,
    GateHeldBackRun, GateHistoryRun, GateQueueTicket, GateRemotePool, GateSlot, GateSlotState,
    GateState,
};

use super::{duration_text, folder_label, runs_text};
use crate::needs_you::waited;

/// The remote pool's title: its builder's, or `REMOTE` when unnamed.
pub(crate) fn remote_title(name: Option<&str>) -> String {
    name.map_or_else(|| "REMOTE".to_owned(), builder_title)
}

/// The title of the builder's pool named `name`.
pub(crate) fn builder_title(name: &str) -> String {
    format!("BUILDER · {}", without_user(name).to_uppercase())
}

/// The host of `name`, an ssh destination whose user says nothing about
/// which machine it is.
fn without_user(name: &str) -> &str {
    match name.rsplit_once('@') {
        Some((_, host)) if !host.is_empty() => host,
        _ => name,
    }
}

/// A live or queued run's usual time in seconds: the median the gate expects
/// of this run, else the `history`'s. An estimate from similar commands
/// gives way to the `history`.
pub(crate) fn usual_seconds(expected: Option<&GateExpected>, history: Option<f64>) -> Option<f64> {
    let median = expected.and_then(|expected| expected.p50);
    if expected.is_some_and(of_similar) {
        history.or(median)
    } else {
        median.or(history)
    }
}

/// The time past which a run is over its usual: the 90th percentile the gate
/// expects of it, else the usual time its row shows. For an estimate from
/// similar commands the `history` comes first.
pub(crate) fn over_limit(expected: Option<&GateExpected>, history: Option<f64>) -> Option<f64> {
    let p90 = expected.and_then(|expected| expected.p90);
    let usual = usual_seconds(expected, history);
    if expected.is_some_and(of_similar) {
        history.or(p90).or(usual)
    } else {
        p90.or(usual)
    }
}

/// What stands in a durations key for the part similar commands differ in.
const LEFT_OUT: [&str; 3] = ["<filter>", "<files>", "<args>"];

/// Whether the gate filled `expected` from similar commands, which its key
/// says by leaving the differing part out.
fn of_similar(expected: &GateExpected) -> bool {
    expected
        .key
        .as_deref()
        .is_some_and(|key| LEFT_OUT.iter().any(|part| key.contains(part)))
}

/// A busy row's tooltip: `base`, then the run's reason and expected time,
/// each only when known.
pub(crate) fn run_tooltip(
    base: String,
    reason: Option<&str>,
    expected: Option<&GateExpected>,
) -> String {
    let reason = reason
        .filter(|reason| !reason.is_empty())
        .map(|reason| format!("Reason: {reason}"));
    let lines = [Some(base), reason, expected.and_then(usually)];
    lines.into_iter().flatten().collect::<Vec<_>>().join("\n")
}

/// The expected time's line; `None` with no median to state.
fn usually(expected: &GateExpected) -> Option<String> {
    let median = duration_text(expected.p50?);
    let within = expected
        .p90
        .map_or_default(|p90| format!(", 9 in 10 within {}", duration_text(p90)));
    let of = if of_similar(expected) {
        " of similar commands"
    } else {
        ""
    };
    let runs = expected
        .n
        .map_or_default(|n| format!(" ({}{of})", runs_text(n)));
    Some(format!("Usually {median}{within}{runs}"))
}

/// Who has reserved a builder and, when its progress is known, what that run is
/// doing, as the builder's pool says it.
pub(crate) fn hold_text(hold: &GateBuilderHold) -> String {
    let who = hold.repo.as_deref().map_or_else(
        || "Reserved for a measurement".to_owned(),
        |repo| format!("Reserved by {repo}"),
    );
    let doing = match hold.still_going {
        _ if hold.measuring => "measuring".to_owned(),
        Some(0) => "waiting for running work".to_owned(),
        Some(runs) => format!("waiting for {}", runs_text(runs)),
        None => return who,
    };
    format!("{who} · {doing}")
}

/// The reserved line's tooltip: the run's command when known, then its
/// process id.
pub(crate) fn hold_tooltip(hold: &GateBuilderHold) -> String {
    let pid = format!("PID {}", hold.pid);
    match hold.command.as_deref() {
        Some(command) => format!("{command}\n{pid}"),
        None => pid,
    }
}

/// A run held back from a builder, as its row says it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HeldBackRow {
    /// The short command, or the process id without one.
    pub(crate) command: String,
    /// The label of the run's folder.
    pub(crate) folder: Option<String>,
    /// When the run began to wait.
    pub(crate) since: Option<DateTime<Utc>>,
    /// What the run waits behind.
    pub(crate) behind: &'static str,
    /// The whole command and folder, each only when known, then what the run
    /// waits behind; `None` with neither.
    pub(crate) tooltip: Option<String>,
}

impl HeldBackRow {
    /// The row's second line: the folder, then what the run waits behind.
    pub(crate) fn detail(&self) -> String {
        match self.folder.as_deref() {
            Some(folder) => format!("{folder} · {}", self.behind),
            None => self.behind.to_owned(),
        }
    }
}

/// The rows of a pool's `held_back` runs, in order, without a run whose live
/// claim already stands in one of the pool's `slots`: one behind a drain may
/// hold a slot while it waits.
pub(crate) fn held_back_rows(
    held_back: &[GateHeldBackRun],
    slots: &[GateSlot],
) -> Vec<HeldBackRow> {
    let in_slot = |pid: u32| {
        let claims = slots.iter().filter_map(|slot| slot.claim.as_ref());
        claims.into_iter().any(|claim| claim.pid == Some(pid))
    };
    held_back
        .iter()
        .filter(|run| !in_slot(run.pid))
        .map(held_back_row)
        .collect()
}

fn held_back_row(run: &GateHeldBackRun) -> HeldBackRow {
    let known = [run.command_line.as_deref(), run.cwd.as_deref()];
    let mut lines: Vec<&str> = known.into_iter().flatten().collect();
    let behind = match run.behind {
        GateBehind::Hold => "behind the measurement",
        GateBehind::Drain => "behind a drain",
        GateBehind::Unknown => "waiting",
    };
    let tooltip = (!lines.is_empty()).then(|| {
        lines.push(behind);
        lines.join("\n")
    });
    HeldBackRow {
        command: run
            .command_line
            .as_deref()
            .map_or_else(|| format!("pid {}", run.pid), protocol::short_command),
        folder: run.cwd.as_deref().map(folder_label),
        since: run.since,
        behind,
        tooltip,
    }
}

/// How many of the builder's own slots every PC's runs take together, and how
/// long ago at `now` the builder said so.
pub(crate) fn own_slots_text(own: &GateBuilderSlots, now: DateTime<Utc>) -> String {
    let of = own.count.map_or_default(|count| format!(" of {count}"));
    let age = own
        .at
        .map_or_default(|at| format!(" · {} ago", waited(now, at)));
    format!("{}{of} taken on the builder itself{age}", own.taken)
}

/// What a builder's pool shows beyond its slots; nothing for a local pool.
#[derive(Default)]
pub(crate) struct Reserve<'a> {
    /// The measuring run that has reserved the builder.
    pub(crate) hold: Option<&'a GateBuilderHold>,
    pub(crate) held_back: Vec<HeldBackRow>,
    pub(crate) own_slots: Option<&'a GateBuilderSlots>,
}

impl Reserve<'_> {
    /// What a slot in `state` that no gate holds reads: a free one of a
    /// reserved builder takes no run.
    pub(crate) fn free_word(&self, state: GateSlotState) -> &'static str {
        if self.hold.is_some() && state == GateSlotState::Free {
            "reserved"
        } else {
            "free"
        }
    }
}

impl<'a> From<&'a GateRemotePool> for Reserve<'a> {
    fn from(pool: &'a GateRemotePool) -> Self {
        Self {
            hold: pool.hold.as_ref(),
            held_back: held_back_rows(&pool.held_back, &pool.slots),
            own_slots: pool.own_slots.as_ref(),
        }
    }
}

impl<'a> From<&'a GateBuilderPool> for Reserve<'a> {
    fn from(pool: &'a GateBuilderPool) -> Self {
        Self {
            hold: pool.hold.as_ref(),
            held_back: held_back_rows(&pool.held_back, &pool.slots),
            own_slots: pool.own_slots.as_ref(),
        }
    }
}

/// The start of every hold and held-back wait of `state`'s builders, whose
/// ages the panel shows.
pub(crate) fn hold_times(state: &GateState) -> impl Iterator<Item = Option<DateTime<Utc>>> {
    let remote = state
        .remote
        .iter()
        .map(|pool| (&pool.hold, &pool.held_back));
    let builders = state.builders.iter();
    remote
        .chain(builders.map(|pool| (&pool.hold, &pool.held_back)))
        .flat_map(|(hold, held_back)| {
            let holds = hold.iter().map(|hold| hold.since);
            holds.chain(held_back.iter().map(|run| run.since))
        })
}

/// The pool id a ticket gives the remote pool, which has none of its own.
const REMOTE_POOL: &str = "host";

/// The builders the queued `ticket` waits for, any of which may take it;
/// `None` for one that waits for a slot of its own machine.
pub(crate) fn waits_for(ticket: &GateQueueTicket, state: &GateState) -> Option<String> {
    let own = ticket.pool.as_deref();
    let first = own.or_else(|| ticket.remote.then_some(REMOTE_POOL));
    let mut names: Vec<&str> = Vec::new();
    for id in first
        .into_iter()
        .chain(ticket.also_pools.iter().map(String::as_str))
    {
        let name = pool_name(id, state);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let (last, others) = names.split_last()?;
    Some(if others.is_empty() {
        format!("waits for {last}")
    } else {
        format!("waits for {} or {last}", others.join(", "))
    })
}

/// The name of `state`'s builder whose pool is `id`; the id itself when no
/// builder has it.
fn pool_name<'a>(id: &'a str, state: &'a GateState) -> &'a str {
    if id == REMOTE_POOL {
        let name = state.remote.as_ref().and_then(|pool| pool.name.as_deref());
        return name.map_or("the remote builder", without_user);
    }
    let pool = state.builders.iter().find(|pool| pool.id == id);
    let name = pool.and_then(|pool| pool.name.as_deref().or(pool.host.as_deref()));
    without_user(name.unwrap_or(id))
}

/// Why a run that did not run remotely ran here, in the gate's own words: the
/// last builder that sent it back, else what kept it here.
pub(crate) fn routing_text(run: &GateHistoryRun) -> Option<String> {
    if run.remote {
        return None;
    }
    run.fell_back
        .last()
        .map(sent_back_text)
        .or_else(|| kept_here_text(run))
}

/// Every attempt on a builder that sent the run back, one a line, then what
/// kept it here; `None` with neither.
pub(crate) fn routing_tooltip(run: &GateHistoryRun) -> Option<String> {
    let attempts = run.fell_back.iter().map(sent_back_text);
    let lines: Vec<String> = attempts.chain(kept_here_text(run)).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn sent_back_text(attempt: &GateFellBack) -> String {
    let reason = &attempt.reason;
    match attempt.host.as_deref() {
        Some(host) => format!("sent back by {}: {reason}", without_user(host)),
        None => format!("sent back: {reason}"),
    }
}

fn kept_here_text(run: &GateHistoryRun) -> Option<String> {
    let reason = run.not_routed.as_deref()?;
    Some(format!("kept here: {reason}"))
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use protocol::GateClaim;

    use super::*;

    fn expected(p50: Option<f64>, p90: Option<f64>, n: Option<u32>) -> GateExpected {
        GateExpected {
            p50,
            p90,
            n,
            key: None,
        }
    }

    #[test]
    fn a_builder_is_titled_by_its_host_without_the_user() {
        assert_eq!(remote_title(Some("builder@box")), "BUILDER · BOX");
        assert_eq!(remote_title(Some("mac-mini")), "BUILDER · MAC-MINI");
        assert_eq!(builder_title("builder@mac-mini"), "BUILDER · MAC-MINI");
        assert_eq!(remote_title(None), "REMOTE");
    }

    #[test]
    fn the_runs_own_median_beats_the_history() {
        let own = expected(Some(240.0), None, None);
        assert_eq!(usual_seconds(Some(&own), Some(600.0)), Some(240.0));
        assert_eq!(usual_seconds(Some(&own), None), Some(240.0));
        let blank = expected(None, Some(900.0), Some(3));
        assert_eq!(usual_seconds(Some(&blank), Some(600.0)), Some(600.0));
        assert_eq!(usual_seconds(None, Some(600.0)), Some(600.0));
        assert_eq!(usual_seconds(None, None), None);
    }

    #[test]
    fn the_ninetieth_percentile_decides_a_run_is_over_its_usual() {
        let own = expected(Some(240.0), Some(900.0), None);
        assert_eq!(over_limit(Some(&own), Some(240.0)), Some(900.0));
        let median_only = expected(Some(240.0), None, None);
        assert_eq!(over_limit(Some(&median_only), Some(240.0)), Some(240.0));
        assert_eq!(over_limit(None, Some(600.0)), Some(600.0));
        assert_eq!(over_limit(None, None), None);
    }

    /// An estimate from the similar commands, not from this exact one.
    fn family(p50: Option<f64>, p90: Option<f64>, n: Option<u32>) -> GateExpected {
        GateExpected {
            key: Some("cargo nextest run -E <filter>".to_owned()),
            ..expected(p50, p90, n)
        }
    }

    #[test]
    fn the_history_beats_an_estimate_from_similar_commands() {
        let similar = family(Some(240.0), Some(900.0), None);
        assert_eq!(usual_seconds(Some(&similar), Some(600.0)), Some(600.0));
        assert_eq!(over_limit(Some(&similar), Some(600.0)), Some(600.0));
        assert_eq!(usual_seconds(Some(&similar), None), Some(240.0));
        assert_eq!(over_limit(Some(&similar), None), Some(900.0));
        let median_only = family(Some(240.0), None, None);
        assert_eq!(over_limit(Some(&median_only), None), Some(240.0));
    }

    #[test]
    fn an_exact_estimate_is_judged_over_its_own_times() {
        let own = expected(Some(240.0), Some(900.0), None);
        assert!(!super::super::over_usual(
            660,
            over_limit(Some(&own), Some(600.0))
        ));
        let median_only = expected(Some(240.0), None, None);
        assert_eq!(over_limit(Some(&median_only), Some(600.0)), Some(240.0));
    }

    #[test]
    fn the_tooltip_says_the_count_is_of_similar_commands() {
        for (n, count) in [
            (30, "(30 runs of similar commands)"),
            (1, "(1 run of similar commands)"),
        ] {
            let lines = added(None, Some(&family(Some(240.0), None, Some(n))));
            let line = lines.first().expect("a median gives a line");
            assert!(line.ends_with(count), "{line}");
        }
        let lines = added(None, Some(&family(Some(240.0), None, None)));
        let line = lines.first().expect("a median gives a line");
        assert!(!line.contains('('), "{line}");
    }

    /// The lines [`run_tooltip`] adds under a `base` line.
    fn added(reason: Option<&str>, expected: Option<&GateExpected>) -> Vec<String> {
        let tip = run_tooltip("base".to_owned(), reason, expected);
        let mut lines = tip.lines().map(str::to_owned);
        assert_eq!(lines.next().as_deref(), Some("base"));
        lines.collect()
    }

    #[test]
    fn the_tooltip_adds_the_reason_and_the_expected_time() {
        let own = expected(Some(240.0), Some(300.0), Some(30));
        let lines = added(Some("release"), Some(&own));
        assert_eq!(lines.len(), 2, "{lines:?}");
        let (reason, usually) = (&lines[0], &lines[1]);
        assert_eq!(reason, "Reason: release");
        for part in ["4m", "5m", "30 runs"] {
            assert!(usually.contains(part), "{part} in {usually}");
        }
    }

    #[test]
    fn the_tooltip_leaves_out_what_is_unknown() {
        assert_eq!(added(None, None), Vec::<String>::new());
        assert_eq!(added(Some(""), None), Vec::<String>::new());
        let no_median = expected(None, Some(300.0), Some(30));
        assert_eq!(added(None, Some(&no_median)), Vec::<String>::new());

        let no_p90 = added(None, Some(&expected(Some(240.0), None, Some(1))));
        let line = no_p90.first().expect("a median gives a line");
        assert!(line.contains("4m") && line.contains("(1 run)"), "{line}");
        assert!(!line.contains("within"), "{line}");

        let no_count = added(None, Some(&expected(Some(240.0), Some(300.0), None)));
        let line = no_count.first().expect("a median gives a line");
        assert!(line.contains("within 5m"), "{line}");
        assert!(!line.contains("run"), "{line}");
    }

    fn at(time: &str) -> DateTime<Utc> {
        time.parse().expect("a moment")
    }

    fn hold(measuring: bool, still_going: Option<u32>) -> GateBuilderHold {
        GateBuilderHold {
            pid: 41,
            repo: Some("yaat".to_owned()),
            measuring,
            still_going,
            ..GateBuilderHold::default()
        }
    }

    #[test]
    fn a_hold_names_its_repo_and_counts_the_runs_it_waits_for() {
        let one = hold_text(&hold(false, Some(1)));
        assert!(one.contains("yaat") && one.ends_with("1 run"), "{one}");
        let three = hold_text(&hold(false, Some(3)));
        assert!(three.ends_with("3 runs"), "{three}");

        let uncounted = hold_text(&hold(false, Some(0)));
        assert!(!uncounted.contains(char::is_numeric), "{uncounted}");
        assert!(uncounted.contains(" · "), "{uncounted}");
        assert_ne!(uncounted, hold_text(&hold(true, None)));

        let unknown = hold_text(&hold(false, None));
        assert!(unknown.ends_with("yaat"), "progress unknown: {unknown}");
    }

    #[test]
    fn a_measuring_hold_ignores_the_runs_still_going() {
        let measuring = hold_text(&hold(true, None));
        assert!(measuring.contains("yaat"), "{measuring}");
        assert_eq!(hold_text(&hold(true, Some(3))), measuring);
    }

    #[test]
    fn a_hold_without_a_repo_still_says_the_builder_is_reserved() {
        let nameless = GateBuilderHold {
            repo: None,
            ..hold(false, Some(2))
        };
        let text = hold_text(&nameless);
        assert!(text.starts_with("Reserved"), "{text}");
        assert!(!text.contains("yaat") && text.ends_with("2 runs"), "{text}");
    }

    #[test]
    fn a_holds_tooltip_is_its_command_and_pid() {
        let bare = hold(false, None);
        assert_eq!(hold_tooltip(&bare), "PID 41");
        let named = GateBuilderHold {
            command: Some("cargo bench".to_owned()),
            ..bare
        };
        assert_eq!(hold_tooltip(&named), "cargo bench\nPID 41");
    }

    fn held(pid: u32, behind: GateBehind) -> GateHeldBackRun {
        GateHeldBackRun {
            pid,
            behind,
            since: Some(at("2026-11-05T09:58:00Z")),
            cwd: Some(r"X:\dev\yaat".to_owned()),
            command_line: Some(r"C:\tools\cargo.exe test".to_owned()),
        }
    }

    fn slot(pid: Option<u32>, state: GateSlotState) -> GateSlot {
        let claim = pid.map(|pid| GateClaim {
            pid: Some(pid),
            ..GateClaim::default()
        });
        GateSlot {
            index: 0,
            name: String::new(),
            state,
            claim,
            stale: None,
            processes: 0,
            last_line: None,
            critical: false,
            extra: None,
        }
    }

    #[test]
    fn held_back_rows_keep_their_order_and_say_what_they_wait_behind() {
        let bare = GateHeldBackRun {
            pid: 9,
            ..GateHeldBackRun::default()
        };
        let runs = [held(7, GateBehind::Hold), held(8, GateBehind::Drain), bare];
        let rows = held_back_rows(&runs, &[]);
        let commands: Vec<&str> = rows.iter().map(|row| row.command.as_str()).collect();
        assert_eq!(commands, ["cargo test", "cargo test", "pid 9"]);
        assert_eq!(rows[0].since, Some(at("2026-11-05T09:58:00Z")));
        assert_eq!(rows[0].folder.as_deref(), Some("dev/yaat"));
        assert!(rows[0].detail().starts_with("dev/yaat · "));
        assert!(rows[0].detail().ends_with(rows[0].behind));
        let tip = rows[0].tooltip.as_deref();
        let whole = format!(
            "C:\\tools\\cargo.exe test\nX:\\dev\\yaat\n{}",
            rows[0].behind
        );
        assert_eq!(tip, Some(whole.as_str()));
        assert_eq!(rows[2].detail(), rows[2].behind, "no folder, no separator");
        assert_eq!((rows[2].since, rows[2].tooltip.as_deref()), (None, None));
        assert!(rows[1].behind.contains("drain"));
        assert_ne!(rows[0].behind, rows[1].behind);
        assert_ne!(rows[0].behind, rows[2].behind);
    }

    #[test]
    fn a_held_back_run_in_a_slot_of_the_pool_has_no_row() {
        let runs = [held(7, GateBehind::Drain), held(8, GateBehind::Drain)];
        let mut stale = slot(Some(8), GateSlotState::Free);
        stale.stale = stale.claim.take();
        let slots = [slot(Some(7), GateSlotState::Busy), stale];
        let rows = held_back_rows(&runs, &slots);
        assert_eq!(
            rows,
            held_back_rows(&runs[1..], &[]),
            "pid 8's claim is stale"
        );
    }

    #[test]
    fn own_slots_say_the_count_and_the_age_only_when_known() {
        let now = at("2026-11-05T10:00:00Z");
        let own = GateBuilderSlots {
            at: Some(at("2026-11-05T09:58:00Z")),
            taken: 3,
            count: Some(4),
        };
        let text = own_slots_text(&own, now);
        assert!(
            text.starts_with("3 of 4 ") && text.ends_with(" · 2m ago"),
            "{text}"
        );
        let uncounted = GateBuilderSlots {
            count: None,
            ..own.clone()
        };
        let text = own_slots_text(&uncounted, now);
        assert!(
            text.starts_with("3 taken") && text.ends_with(" · 2m ago"),
            "{text}"
        );
        let undated = GateBuilderSlots { at: None, ..own };
        let text = own_slots_text(&undated, now);
        assert!(text.starts_with("3 of 4 ") && !text.contains('·'), "{text}");
    }

    fn remote(name: Option<&str>) -> GateRemotePool {
        let mut pool: GateRemotePool = serde_json::from_str("{}").expect("an empty pool");
        pool.name = name.map(str::to_owned);
        pool
    }

    fn builder(id: &str, name: Option<&str>, host: Option<&str>) -> GateBuilderPool {
        GateBuilderPool {
            id: id.to_owned(),
            name: name.map(str::to_owned),
            host: host.map(str::to_owned),
            ..serde_json::from_str(r#"{"id":""}"#).expect("an empty pool")
        }
    }

    /// A state of a remote pool `builder@box` and builders `aa` (named
    /// `builder@mac-mini`), `bb` (of host `tower`) and `cc` (nameless).
    fn builders_state() -> GateState {
        GateState {
            remote: Some(remote(Some("builder@box"))),
            builders: vec![
                builder("aa", Some("builder@mac-mini"), Some("elsewhere")),
                builder("bb", None, Some("tower")),
                builder("cc", None, None),
            ],
            ..serde_json::from_str("{}").expect("an empty state")
        }
    }

    fn ticket(remote: bool, pool: Option<&str>, also: &[&str]) -> GateQueueTicket {
        GateQueueTicket {
            remote,
            pool: pool.map(str::to_owned),
            also_pools: also.iter().map(|id| (*id).to_owned()).collect(),
            ..serde_json::from_str(r#"{"kind":"heavy","pid":1}"#).expect("a ticket")
        }
    }

    #[test]
    fn a_ticket_waits_for_its_builders_in_order_without_repeats() {
        let state = builders_state();
        let cases: [(GateQueueTicket, &str); 7] = [
            (ticket(true, None, &[]), " box"),
            (ticket(false, Some("aa"), &[]), " mac-mini"),
            (ticket(true, Some("bb"), &["host"]), " tower or box"),
            (ticket(true, None, &["aa", "bb"]), " box, mac-mini or tower"),
            (
                ticket(true, None, &["host", "aa", "aa"]),
                " box or mac-mini",
            ),
            (ticket(false, None, &["cc", "dd"]), " cc or dd"),
            (ticket(false, Some("host"), &[]), " box"),
        ];
        for (ticket, names) in cases {
            let text = waits_for(&ticket, &state).expect("a builder to wait for");
            assert!(text.ends_with(names), "{names} in {text}");
            assert_eq!(text.matches("box").count(), names.matches("box").count());
        }
        assert_eq!(waits_for(&ticket(false, None, &[]), &state), None);
    }

    #[test]
    fn a_ticket_for_an_unnamed_remote_pool_still_waits_for_something() {
        let mut state = builders_state();
        state.remote = Some(remote(None));
        let unnamed = waits_for(&ticket(true, None, &[]), &state);
        assert!(unnamed.is_some());
        state.remote = None;
        assert_eq!(waits_for(&ticket(true, None, &[]), &state), unnamed);
    }

    /// A run that `attempts` on builders sent back, each a reason and a host.
    fn routed(not_routed: Option<&str>, attempts: &[(&str, Option<&str>)]) -> GateHistoryRun {
        let attempt = |&(reason, host): &(&str, Option<&str>)| GateFellBack {
            reason: reason.to_owned(),
            host: host.map(str::to_owned),
        };
        GateHistoryRun {
            not_routed: not_routed.map(str::to_owned),
            fell_back: attempts.iter().map(attempt).collect(),
            ..serde_json::from_str(r#"{"kind":"heavy","pid":1}"#).expect("a run")
        }
    }

    #[test]
    fn a_runs_routing_is_its_last_attempt_else_why_it_stayed() {
        let run = routed(
            Some("no pattern"),
            &[
                ("full", Some("builder@box")),
                ("unreachable", Some("tower")),
            ],
        );
        let text = routing_text(&run).expect("a last attempt");
        assert!(text.ends_with("tower: unreachable"), "{text}");
        let hostless = routing_text(&routed(None, &[("full", None)])).expect("an attempt");
        assert!(hostless.ends_with(": full"), "{hostless}");

        let kept = routing_text(&routed(Some("no pattern"), &[])).expect("a reason");
        assert!(kept.ends_with(": no pattern"), "{kept}");
        assert_eq!(routing_text(&routed(None, &[])), None);

        let ran_remotely = GateHistoryRun {
            remote: true,
            ..run
        };
        assert_eq!(routing_text(&ran_remotely), None);
    }

    #[test]
    fn a_runs_routing_tooltip_lists_every_attempt_then_why_it_stayed() {
        let attempts = [("full", Some("builder@box")), ("unreachable", None)];
        let tip = routing_tooltip(&routed(Some("no pattern"), &attempts)).expect("lines");
        let lines: Vec<&str> = tip.lines().collect();
        assert_eq!(lines.len(), 3, "{tip}");
        assert!(lines[0].ends_with(" box: full"), "{tip}");
        assert!(lines[1].ends_with(": unreachable"), "{tip}");
        assert!(lines[2].ends_with(": no pattern"), "{tip}");
        assert_eq!(routing_tooltip(&routed(None, &[])), None);
    }

    #[test]
    fn only_a_free_slot_of_a_reserved_pool_reads_otherwise() {
        let mut pool = remote(None);
        let free = Reserve::from(&pool).free_word(GateSlotState::Free);
        pool.hold = Some(hold(false, None));
        let reserve = Reserve::from(&pool);
        assert_ne!(reserve.free_word(GateSlotState::Free), free);
        assert_eq!(reserve.free_word(GateSlotState::Unknown), free);
    }

    #[test]
    fn a_young_hold_or_held_back_run_keeps_the_panel_fresh() {
        let now = at("2026-11-05T10:00:00Z");
        let young = Some(at("2026-11-05T09:59:30Z"));
        let mut state = builders_state();
        assert!(!super::super::fresh(&state, now));
        state.builders[0].hold = Some(GateBuilderHold {
            since: young,
            ..hold(true, None)
        });
        assert!(super::super::fresh(&state, now), "a builder's hold");

        let mut state = builders_state();
        let pool = state.remote.as_mut().expect("a remote pool");
        pool.held_back = vec![held(7, GateBehind::Hold)];
        assert!(!super::super::fresh(&state, now), "two minutes held back");
        let pool = state.remote.as_mut().expect("a remote pool");
        pool.held_back[0].since = young;
        assert!(super::super::fresh(&state, now), "a run held back lately");
    }

    #[test]
    fn a_key_that_leaves_out_its_files_or_arguments_is_of_similar_commands() {
        for key in ["cargo fmt <files>", "pwsh x.ps1 <args>"] {
            let similar = GateExpected {
                key: Some(key.to_owned()),
                ..expected(Some(240.0), None, None)
            };
            assert_eq!(
                usual_seconds(Some(&similar), Some(600.0)),
                Some(600.0),
                "{key}"
            );
        }
    }
}
