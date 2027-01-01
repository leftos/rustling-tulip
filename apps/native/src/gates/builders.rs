//! What the Gates panel says of a builder's pool and of one run: the text
//! and the figures its view chooses between.

use protocol::GateExpected;

use super::{duration_text, runs_text};

/// The remote pool's title: its builder's, or `REMOTE` when unnamed.
pub(crate) fn remote_title(name: Option<&str>) -> String {
    name.map_or_else(|| "REMOTE".to_owned(), builder_title)
}

/// The title of the builder's pool named `name`, an ssh destination whose
/// user says nothing about which machine it is.
pub(crate) fn builder_title(name: &str) -> String {
    let host = match name.rsplit_once('@') {
        Some((_, host)) if !host.is_empty() => host,
        _ => name,
    };
    format!("BUILDER · {}", host.to_uppercase())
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

/// Whether the gate filled `expected` from similar commands, which its key
/// says by leaving the differing part out.
fn of_similar(expected: &GateExpected) -> bool {
    expected
        .key
        .as_deref()
        .is_some_and(|key| key.contains("<filter>"))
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

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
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
}
