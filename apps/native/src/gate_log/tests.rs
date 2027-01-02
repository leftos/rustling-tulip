//! The model's specs: what a view takes, asks for, drops, and where its tabs
//! open.

use super::*;

const HOST: HostKey = HostKey::Local;

fn run() -> RunKey {
    (
        42,
        DateTime::from_timestamp(1_700_000_000, 0).expect("a time"),
    )
}

fn line(at_ms: u64, text: &str) -> GateLogLine {
    let kind = if text.starts_with("gate: ") {
        GateLogLineKind::Verdict
    } else {
        GateLogLineKind::Command
    };
    let text = text.to_owned();
    GateLogLine { at_ms, kind, text }
}

/// The lines numbered `numbers` of a log of `total`, unasked.
fn part(numbers: Range<u64>, total: u64) -> LinesPart {
    LinesPart {
        first: numbers.start,
        lines: numbers
            .map(|n| line(n * 1000, &format!("line {n}")))
            .collect(),
        total,
        reset: false,
        request_id: None,
    }
}

fn first(numbers: Range<u64>, total: u64) -> LinesPart {
    LinesPart {
        reset: true,
        ..part(numbers, total)
    }
}

fn answer(id: &str, numbers: Range<u64>, total: u64) -> LinesPart {
    LinesPart {
        request_id: Some(id.to_owned()),
        ..part(numbers, total)
    }
}

/// A reset whose last line is the verdict `text`.
fn ended(total: u64, text: &str) -> LinesPart {
    let mut part = first(0..total, total);
    *part.lines.last_mut().expect("a last line") = line(total * 1000, text);
    part
}

fn outline(failures: &[u64], back: Option<u64>) -> Outline {
    Outline {
        begun_at: None,
        stages: back
            .map(|line| stage(GateLogStageKind::BroughtBack, line))
            .into_iter()
            .collect(),
        failures: failures
            .iter()
            .map(|line| GateLogFailure {
                title: "t".to_owned(),
                line: *line,
                lines: 3,
                at_ms: 0,
            })
            .collect(),
        more_failures: false,
        programs: Vec::new(),
    }
}

fn stage(kind: GateLogStageKind, line: u64) -> GateLogStage {
    GateLogStage {
        kind,
        label: None,
        line,
        took_ms: 0,
        open_since_ms: None,
    }
}

/// Tab `a` reading a run's log, its view asked for as `v1`.
fn opened() -> GateLogs {
    let mut logs = GateLogs::default();
    let (ask, _) = logs.open_tab(&HOST, run(), "a", "v1".to_owned());
    assert!(matches!(
        ask,
        Some(ClientMessage::ViewGateLog { pid: 42, request_id: Some(id), .. }) if id == "v1"
    ));
    logs
}

fn view(logs: &GateLogs) -> &GateLogView {
    logs.tab("a").expect("tab a reads the view")
}

/// The ranges a draw of `rows` by tab `a` asks for, under ids from `id`.
fn asks(logs: &mut GateLogs, rows: Range<u64>, id: &str) -> Vec<(u64, u32)> {
    let drawn = logs.drawn("a", rows, || id.to_owned());
    let range = |(_, msg)| match msg {
        ClientMessage::ReadGateLogLines { first, count, .. } => Some((first, count)),
        _ => None,
    };
    let ranges: Option<Vec<(u64, u32)>> = drawn.asks.into_iter().map(range).collect();
    ranges.expect("a draw sends range requests only")
}

fn lands(logs: &mut GateLogs, part: LinesPart) -> bool {
    logs.on_lines(&HOST, run(), part).is_some()
}

#[test]
fn two_tabs_share_a_view_and_the_last_to_go_stops_it() {
    let mut logs = opened();
    let (ask, _) = logs.open_tab(&HOST, run(), "b", "v2".to_owned());
    assert!(ask.is_none(), "the view is shared");
    assert_eq!(logs.tab_ids(), ["a", "b"]);
    assert!(logs.close_tab("a").is_none(), "b still reads it");
    let (host, msg) = logs.close_tab("b").expect("the last reader stops it");
    assert_eq!(host, HOST);
    assert!(matches!(msg, ClientMessage::UnviewGateLog { pid: 42, .. }));
}

#[test]
fn an_older_views_leftovers_are_dropped() {
    let mut logs = opened();
    assert!(!lands(&mut logs, part(0..3, 3)), "lines before the reset");
    assert!(logs.on_outline(&HOST, run(), outline(&[], None)).is_none());
    assert!(!lands(&mut logs, answer("old", 0..3, 3)), "an unknown id");
    assert!(!view(&logs).heard());
    assert!(lands(&mut logs, first(0..3, 3)));
    assert!(logs.on_outline(&HOST, run(), outline(&[], None)).is_some());
    assert_eq!(view(&logs).total(), 3);
}

#[test]
fn rows_in_view_and_their_margin_are_asked_for_once() {
    let mut logs = opened();
    lands(&mut logs, first(4000..5000, 5000));
    assert_eq!(asks(&mut logs, 1000..1040, "r"), [(800, 440)]);
    assert_eq!(asks(&mut logs, 1000..1040, "r"), [], "asked for already");
    assert_eq!(
        asks(&mut logs, 3900..3940, "s"),
        [(3700, 300)],
        "only what is not held"
    );
    assert_eq!(
        asks(&mut logs, 0..2000, "t"),
        [(0, 800), (1240, 960)],
        "around the one asked"
    );
}

#[test]
fn a_long_run_is_asked_for_a_thousand_at_a_time() {
    let mut logs = opened();
    lands(&mut logs, first(4000..5000, 5000));
    let mut ids = 0..;
    let drawn = logs.drawn("a", 0..2000, || format!("r{:?}", ids.next()));
    assert_eq!(drawn.asks.len(), 3);
    assert!(drawn.moved);
}

#[test]
fn a_short_answer_has_the_rest_asked_for_and_an_empty_one_gives_up() {
    let mut logs = opened();
    lands(&mut logs, first(900..1000, 1000));
    assert_eq!(asks(&mut logs, 0..10, "r1"), [(0, 210)]);
    assert!(lands(&mut logs, answer("r1", 0..50, 1000)));
    assert_eq!(asks(&mut logs, 0..10, "r2"), [(50, 160)]);
    assert!(lands(&mut logs, answer("r2", 0..0, 1000)));
    assert_eq!(asks(&mut logs, 0..10, "r3"), [], "nothing came: given up");
    assert!(lands(&mut logs, part(1000..1001, 1001)));
    assert_eq!(
        asks(&mut logs, 0..10, "r4"),
        [(50, 160)],
        "news came: asked again"
    );
}

#[test]
fn a_refused_range_is_not_asked_for_again_until_news() {
    let mut logs = opened();
    lands(&mut logs, first(900..1000, 1000));
    asks(&mut logs, 0..10, "r1");
    assert!(logs.on_refused(&HOST, "r1", "unreadable", None));
    assert_eq!(view(&logs).refusal(), None, "the view itself goes on");
    assert_eq!(asks(&mut logs, 0..10, "r2"), []);
    logs.on_outline(&HOST, run(), outline(&[], None));
    assert_eq!(asks(&mut logs, 0..10, "r3"), [(0, 210)]);
}

#[test]
fn a_refused_view_shows_why_until_asked_for_again() {
    let mut logs = opened();
    assert!(!logs.on_refused(&HostKey::Remote("box".to_owned()), "v1", "no", None));
    assert!(logs.on_refused(&HOST, "v1", "no", Some("not_found")));
    let refusal = view(&logs).refusal().expect("refused");
    assert_eq!(
        (refusal.message.as_str(), refusal.code.as_deref()),
        ("no", Some("not_found"))
    );
    assert!(
        logs.open_tab(&HOST, run(), "b", "v2".to_owned())
            .0
            .is_some()
    );
    assert_eq!(view(&logs).refusal(), None);
}

#[test]
fn a_reconnect_keeps_the_lines_and_asks_again() {
    let mut logs = opened();
    lands(&mut logs, first(900..1000, 1000));
    asks(&mut logs, 0..10, "r1");
    logs.reset_host(&HOST);
    assert!(view(&logs).line(950).is_some(), "what it holds stays");
    assert_eq!(asks(&mut logs, 0..10, "r2"), [], "nothing to ask yet");
    assert!(logs.resend(|_, _| false, || "v2".to_owned()).is_empty());
    assert_eq!(logs.resend(|_, _| true, || "v2".to_owned()).len(), 1);
    assert!(
        !lands(&mut logs, answer("r1", 0..210, 1000)),
        "the old connection's"
    );
    // A log that cannot be read yet answers before the first reset.
    assert_eq!(asks(&mut logs, 0..10, "r3"), [(0, 210)]);
    assert!(!lands(&mut logs, part(0..5, 1000)));
    assert!(lands(&mut logs, answer("r3", 0..210, 1000)));
    assert!(view(&logs).line(5).is_some());
    assert!(lands(&mut logs, first(0..2, 2)));
    assert!(view(&logs).line(5).is_none(), "the reset starts over");
}

#[test]
fn a_view_drops_the_lines_farthest_from_the_rows_in_view() {
    let mut logs = opened();
    let total = MAX_HELD as u64 + 1000;
    lands(&mut logs, first(0..1000, total));
    asks(&mut logs, 0..10, "r");
    lands(&mut logs, part(1000..total, total));
    assert!(view(&logs).line(0).is_some());
    assert!(view(&logs).line(MAX_HELD as u64 - 1).is_some());
    assert!(view(&logs).line(MAX_HELD as u64).is_none());
}

#[test]
fn a_tab_opens_by_how_the_log_ends() {
    let cases = [
        ("still going", outline(&[3], None), (true, None)),
        ("gate: passed in 4 s", outline(&[3], None), (true, None)),
        (
            "gate: FAILED (status 1)",
            outline(&[3, 6], Some(8)),
            (false, Some(3)),
        ),
        (
            "gate: FAILED (status 1)",
            outline(&[], Some(8)),
            (false, Some(7)),
        ),
        (
            "gate: TIMED OUT (600 s)",
            outline(&[], None),
            (false, Some(9)),
        ),
    ];
    for (last, outline, (following, at)) in cases {
        let mut logs = opened();
        let sent = (!outline.failures.is_empty()).then_some(at).flatten();
        assert_eq!(
            logs.on_lines(&HOST, run(), ended(10, last)),
            Some(Vec::new())
        );
        let jumps = logs.on_outline(&HOST, run(), outline).expect("taken");
        let want: Vec<(String, u64)> = at.map(|at| ("a".to_owned(), at)).into_iter().collect();
        assert_eq!(jumps, want, "{last}");
        assert_eq!(logs.tab_following("a"), Some(following), "{last}");
        assert_eq!(view(&logs).sent_to("a"), sent, "{last}");
    }
}

#[test]
fn a_run_that_fails_while_followed_stays_at_the_end() {
    let mut logs = opened();
    lands(&mut logs, first(0..9, 9));
    logs.on_outline(&HOST, run(), outline(&[], None));
    let mut verdict = part(9..10, 10);
    verdict.lines = vec![line(9000, "gate: FAILED (status 1)")];
    assert!(lands(&mut logs, verdict));
    assert_eq!(
        logs.on_outline(&HOST, run(), outline(&[3], None)),
        Some(Vec::new())
    );
    assert_eq!(logs.tab_following("a"), Some(true));
    let (_, jump) = logs.open_tab(&HOST, run(), "b", "v2".to_owned());
    assert_eq!(jump, Some(3), "a tab opened now starts at the failure");
}

#[test]
fn a_reset_chooses_again_only_for_a_tab_that_follows() {
    for follows in [true, false] {
        let mut logs = opened();
        lands(&mut logs, first(0..10, 10));
        logs.on_outline(&HOST, run(), outline(&[], None));
        logs.scrolled("a", follows);
        lands(&mut logs, ended(10, "gate: FAILED (status 1)"));
        let jumps = logs
            .on_outline(&HOST, run(), outline(&[3], None))
            .expect("taken");
        assert_eq!(jumps.len(), usize::from(follows));
        assert_eq!(logs.tab_following("a"), Some(false));
        assert_eq!(view(&logs).sent_to("a"), follows.then_some(3));
    }
}

#[test]
fn the_margin_shows_a_seconds_first_row() {
    let mut logs = opened();
    let times = [0, 900, 1000, 3_725_000, 2000, 2100, 3000];
    let mut part = first(10..17, 17);
    part.lines = times.iter().map(|at| line(*at, "x")).collect();
    lands(&mut logs, part);
    let shown: Vec<Option<String>> = (9..17).map(|n| view(&logs).margin_time(n)).collect();
    let shown: Vec<&str> = shown.iter().map(|at| at.as_deref().unwrap_or("")).collect();
    assert_eq!(shown, ["", "0:00", "", "0:01", "1:02:05", "", "", ""]);
}

#[test]
fn the_margin_looks_no_farther_than_200_rows_up() {
    let mut logs = opened();
    let mut part = first(0..202, 202);
    part.lines = (0..202)
        .map(|n| match n {
            0 => 9000,
            200 => 6000,
            201 => 7000,
            _ => 5000,
        })
        .map(|at| line(at, "x"))
        .collect();
    lands(&mut logs, part);
    assert_eq!(view(&logs).margin_time(200), None, "row 0 is later");
    assert_eq!(view(&logs).margin_time(201).as_deref(), Some("0:07"));
}

#[test]
fn the_line_a_tab_was_sent_to_stays_until_a_hand_scroll_follow_or_reset() {
    let sent = |logs: &GateLogs| view(logs).sent_line("a");
    let mut logs = opened();
    lands(&mut logs, first(0..10, 10));
    logs.on_outline(&HOST, run(), outline(&[], None));
    logs.sent("a", SentTo::Failure(4));
    assert_eq!(sent(&logs), Some(4));
    logs.sent("a", SentTo::Stage(2));
    assert_eq!(sent(&logs), Some(2));
    logs.found("a", 6);
    assert_eq!(
        (sent(&logs), logs.tab_following("a")),
        (Some(6), Some(false))
    );
    logs.scrolled("a", false);
    assert_eq!(sent(&logs), None, "scrolled by hand");
    logs.found("a", 6);
    logs.resume("a");
    assert_eq!(sent(&logs), None, "following");
    logs.found("a", 6);
    lands(&mut logs, first(0..10, 10));
    assert_eq!(sent(&logs), None, "reset");

    let mut logs = opened();
    lands(&mut logs, ended(10, "gate: FAILED (status 1)"));
    logs.on_outline(&HOST, run(), outline(&[3], None));
    assert_eq!(sent(&logs), Some(3), "the opening place");
}

#[test]
fn a_failures_block_is_its_own_lines() {
    let mut logs = opened();
    lands(&mut logs, first(0..10, 10));
    logs.on_outline(&HOST, run(), outline(&[2, 7], None));
    let marked: Vec<u64> = (0..12).filter(|n| view(&logs).in_failure(*n)).collect();
    assert_eq!(marked, [2, 3, 4, 7, 8, 9]);
}

#[test]
fn an_answer_never_shrinks_the_log_and_news_may() {
    // What arrives, then the total, whether line 2999 is held, whether the
    // verdict stands and whether line 5 is.
    let cases = [
        (
            "answer, grown",
            answer("r", 0..210, 3500),
            (3500, true, true, true),
        ),
        (
            "answer, smaller",
            answer("r", 0..210, 100),
            (3000, true, true, true),
        ),
        (
            "empty answer",
            answer("r", 0..0, 0),
            (3000, true, true, false),
        ),
        ("news, smaller", part(0..50, 100), (100, false, false, true)),
    ];
    for (name, arrives, want) in cases {
        let mut logs = opened();
        let mut newest = first(2000..3000, 3000);
        *newest.lines.last_mut().expect("a last line") = line(0, "gate: FAILED (status 1)");
        lands(&mut logs, newest);
        assert_eq!(asks(&mut logs, 0..10, "r"), [(0, 210)]);
        assert!(lands(&mut logs, arrives), "{name}");
        let view = view(&logs);
        let got = (
            view.total(),
            view.line(2999).is_some(),
            view.failed(),
            view.line(5).is_some(),
        );
        assert_eq!(got, want, "{name}");
        if name == "empty answer" {
            assert_eq!(asks(&mut logs, 0..10, "r2"), [], "{name}: given up");
        }
    }
}

/// A lone line of `chars` characters, numbered `number` of a log of `total`.
fn wide(number: u64, chars: usize, total: u64) -> LinesPart {
    LinesPart {
        lines: vec![line(0, &"\u{e9}".repeat(chars))],
        ..part(number..number + 1, total)
    }
}

#[test]
fn a_held_line_has_its_tabs_drawn_out_and_counts_them() {
    let mut logs = opened();
    lands(&mut logs, first(0..1, 1));
    let indented = LinesPart {
        lines: vec![line(0, "\tat Bed.water")],
        ..part(1..2, 2)
    };
    lands(&mut logs, indented);
    let held = view(&logs).line(1).map(|line| line.text.as_str());
    assert_eq!(held, Some("        at Bed.water"));
    assert_eq!(view(&logs).longest(), 20);
}

#[test]
fn the_longest_line_counts_until_the_next_reset() {
    let most = MAX_HELD as u64;
    let mut logs = opened();
    assert_eq!(view(&logs).longest(), 0);
    lands(&mut logs, first(0..3, 3));
    assert_eq!(view(&logs).longest(), "line 0".len());
    lands(&mut logs, wide(3, 90, 4));
    lands(&mut logs, wide(4, 40, 5));
    assert_eq!(view(&logs).longest(), 90, "cells, not bytes");

    let end = most + 100;
    asks(&mut logs, end - 10..end, "r");
    lands(&mut logs, part(5..end, end));
    assert!(view(&logs).line(3).is_none(), "the longest was dropped");
    assert_eq!(view(&logs).longest(), 90, "and still counts");

    lands(&mut logs, first(0..1, 1));
    assert_eq!(view(&logs).longest(), "line 0".len());
}
