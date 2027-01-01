//! What the gate's files say about its builders that `gate-state` does not report.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::Path;

use chrono::DateTime;
use serde_json::{Map, Value};
use tracing::debug;

use ::gate_state::v1::{BoxSlotHolder, BoxSlotsRecord};
use ::gate_state::{Behind, BuilderHold, FellBack, HeldBackRun};

use super::{count, inner_command, iso};

/// The ssh destination `gate/remote.json` under `local_app_data` names, its
/// `host` key matched in any case as the gate matches it. A missing or
/// unreadable file is no name, logged at debug only: the remote pool's own
/// `problem` is what tells the user.
pub(super) fn remote_host_name(local_app_data: &Path) -> Option<String> {
    let path = local_app_data.join("gate").join("remote.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                debug!(%error, path = %path.display(), "gate state: remote.json could not be read");
            }
            return None;
        }
    };
    match serde_json::from_str::<Map<String, Value>>(text.trim_start_matches('\u{feff}')) {
        Ok(fields) => host_of(&fields),
        Err(error) => {
            debug!(%error, path = %path.display(), "gate state: remote.json does not parse");
            None
        }
    }
}

fn host_of(fields: &Map<String, Value>) -> Option<String> {
    fields
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("host"))
        .and_then(|(_, value)| value.as_str())
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
}

/// A measuring run that has reserved a builder. The builder is its own once the builder admitted it.
pub(super) fn hold_of(hold: &BuilderHold) -> protocol::GateBuilderHold {
    protocol::GateBuilderHold {
        pid: hold.pid,
        since: hold.since.as_deref().and_then(iso),
        repo: hold.repo.clone(),
        command: hold.command.clone(),
        measuring: hold.admitted.is_some(),
        still_going: hold.still_going,
    }
}

/// The runs waiting behind a builder's hold or drain, in the crate's order.
pub(super) fn held_back_of(runs: &[HeldBackRun]) -> Vec<protocol::GateHeldBackRun> {
    runs.iter()
        .map(|run| protocol::GateHeldBackRun {
            pid: run.pid,
            behind: match run.behind {
                Behind::Hold => protocol::GateBehind::Hold,
                Behind::Drain => protocol::GateBehind::Drain,
            },
            since: run.since.as_deref().and_then(iso),
            cwd: run.cwd.clone(),
            command_line: run
                .command_line
                .as_deref()
                .map(|line| inner_command(line).to_owned()),
        })
        .collect()
}

/// A builder's own slots, from its last answer to this PC: the slots its holders name, each once, the claims the
/// answer left out and the claim files the builder could not read, which it counts as held.
///
/// The moment is cut to its whole minute: every run sent to the builder rewrites the answer, and [`super::same_state`]
/// compares it, so an uncut moment would push a new state for each rewrite that changed nothing else.
pub(super) fn own_slots_of(answer: &BoxSlotsRecord) -> protocol::GateBuilderSlots {
    let slots: BTreeSet<usize> = answer
        .holders
        .iter()
        .map(|holder| match holder {
            BoxSlotHolder::Session { slot, .. } | BoxSlotHolder::Hold { slot, .. } => *slot,
        })
        .collect();
    let seconds = answer.at.as_second();
    protocol::GateBuilderSlots {
        at: DateTime::from_timestamp(seconds - seconds.rem_euclid(60), 0),
        taken: count(
            slots
                .len()
                .saturating_add(answer.more)
                .saturating_add(answer.unreadable),
        ),
        count: answer.count,
    }
}

/// One attempt on a builder that sent a run back.
pub(super) fn fell_back_of(attempt: &FellBack) -> protocol::GateFellBack {
    protocol::GateFellBack {
        reason: attempt.reason.clone(),
        host: attempt.host.clone(),
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use chrono::{DateTime, Utc};
    use serde_json::{Value, json};

    use ::gate_state::{RemotePool, RunState};

    use super::super::tests::{journal_run, queued};
    use super::super::{
        RepoFolders, builder_of, claim_of, history_run_of, remote_of, same_state, ticket_of,
    };
    use super::{Behind, BoxSlotsRecord, BuilderHold, FellBack, HeldBackRun, remote_host_name};

    /// A fresh local application data folder holding `gate/remote.json` with `text`, or no such file.
    fn data_dir(test: &str, text: Option<&str>) -> PathBuf {
        let root =
            option_env!("CARGO_TARGET_TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = root.join("rt-gate-builders").join(test);
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("the test's folder clears");
        }
        fs::create_dir_all(dir.join("gate")).expect("the gate folder is created");
        if let Some(text) = text {
            fs::write(dir.join("gate").join("remote.json"), text).expect("remote.json is written");
        }
        dir
    }

    fn name_in(test: &str, text: Option<&str>) -> Option<String> {
        remote_host_name(&data_dir(test, text))
    }

    #[test]
    fn the_remote_name_is_the_host_key_in_any_case() {
        let lower = name_in("lower", Some(r#"{"host":"builder@box","slots":2}"#));
        assert_eq!(lower.as_deref(), Some("builder@box"));
        let mixed = name_in("mixed", Some(r#"{"slots":2,"Host":"box"}"#));
        assert_eq!(mixed.as_deref(), Some("box"));
        let marked = name_in("marked", Some("\u{feff}{\"HOST\":\"box\"}"));
        assert_eq!(marked.as_deref(), Some("box"));
    }

    #[test]
    fn a_remote_file_naming_no_host_gives_no_name() {
        assert_eq!(name_in("no_file", None), None);
        for (test, text) in [
            ("no_key", r#"{"slots":2}"#),
            ("bad_json", r#"{"host":"box""#),
            ("not_an_object", r#"["box"]"#),
            ("wrong_type", r#"{"host":7}"#),
            ("empty", r#"{"host":""}"#),
        ] {
            assert_eq!(name_in(test, Some(text)), None, "{test}");
        }
    }

    fn claim(value: &Value) -> protocol::GateClaim {
        claim_of(value, &RepoFolders::default())
    }

    #[test]
    fn a_claim_carries_the_runs_reason_and_expected_time() {
        let claim = claim(&json!({
            "reason": "release",
            "expected": {"p50": 240.5, "p90": 300.0, "n": 30, "key": "cargo test"},
        }));
        assert_eq!(claim.reason.as_deref(), Some("release"));
        assert_eq!(
            claim.expected,
            Some(protocol::GateExpected {
                p50: Some(240.5),
                p90: Some(300.0),
                n: Some(30),
                key: Some("cargo test".to_owned()),
            })
        );
    }

    #[test]
    fn a_claim_without_a_usable_reason_or_expected_time_has_none() {
        for value in [json!({"pid": 1}), json!({"reason": 4, "expected": "soon"})] {
            let claim = claim(&value);
            assert_eq!(claim.reason, None, "{value}");
            assert_eq!(claim.expected, None, "{value}");
        }
    }

    /// A remote pool with no hold, no held-back run and no answer from its builder.
    fn quiet_pool() -> RemotePool {
        RemotePool {
            count: 4,
            problem: None,
            slots: Vec::new(),
            hold: None,
            held_back: Vec::new(),
            box_slots: None,
        }
    }

    fn remote(pool: &RemotePool) -> protocol::GateRemotePool {
        remote_of(pool, &RepoFolders::default())
    }

    fn utc(text: &str) -> DateTime<Utc> {
        text.parse().expect("a moment")
    }

    #[test]
    fn a_pool_with_nothing_of_its_builder_says_so() {
        let wire = remote(&quiet_pool());
        assert_eq!(wire.hold, None);
        assert_eq!(wire.held_back, []);
        assert_eq!(wire.own_slots, None);
    }

    #[test]
    fn a_hold_is_measuring_once_the_builder_admitted_it() {
        let waiting = BuilderHold {
            pid: 41,
            since: Some("2026-10-01T11:00:00.5000000Z".to_owned()),
            repo: Some("yaat".to_owned()),
            command: Some("cargo bench".to_owned()),
            admitted: None,
            still_going: Some(2),
        };
        let mut pool = quiet_pool();
        pool.hold = Some(waiting.clone());
        let expected = protocol::GateBuilderHold {
            pid: 41,
            since: Some(utc("2026-10-01T11:00:00.5Z")),
            repo: Some("yaat".to_owned()),
            command: Some("cargo bench".to_owned()),
            measuring: false,
            still_going: Some(2),
        };
        assert_eq!(remote(&pool).hold, Some(expected.clone()));

        pool.hold = Some(BuilderHold {
            since: Some("lately".to_owned()),
            admitted: Some("2026-10-01T11:05:00Z".to_owned()),
            still_going: None,
            ..waiting
        });
        let measuring = protocol::GateBuilderHold {
            since: None,
            measuring: true,
            still_going: None,
            ..expected
        };
        assert_eq!(remote(&pool).hold, Some(measuring));
    }

    #[test]
    fn held_back_runs_keep_the_crates_order_and_lose_the_gate_around_their_command() {
        let run = |pid, behind, since: &str| HeldBackRun {
            pid,
            behind,
            since: Some(since.to_owned()),
            cwd: Some("X:\\dev\\yaat".to_owned()),
            command_line: Some("gate.exe run --slot heavy -- cargo test".to_owned()),
        };
        let mut pool = quiet_pool();
        pool.held_back = vec![
            run(9, Behind::Drain, "2026-10-01T11:00:00Z"),
            run(7, Behind::Hold, "lately"),
        ];
        let wire = |pid, behind, since| protocol::GateHeldBackRun {
            pid,
            behind,
            since,
            cwd: Some("X:\\dev\\yaat".to_owned()),
            command_line: Some("cargo test".to_owned()),
        };
        let expected = [
            wire(
                9,
                protocol::GateBehind::Drain,
                Some(utc("2026-10-01T11:00:00Z")),
            ),
            wire(7, protocol::GateBehind::Hold, None),
        ];
        assert_eq!(remote(&pool).held_back, expected);
    }

    /// The builder's answer read on this PC at `at`: two sessions and a hold on two slots, and one claim left out.
    fn answer(at: &str) -> BoxSlotsRecord {
        let session = |slot: u32, name: &str| {
            json!({
                "kind": "session", "slot": slot, "session": name, "pc": "PC", "repo": "yaat",
                "command": "cargo test", "taken": "2026-10-01T11:00:00Z",
            })
        };
        let hold = json!({
            "kind": "hold", "slot": 2, "holder": "bench", "ceiling": 600, "builderPid": 5,
            "started": "2026-10-01T11:00:00Z",
        });
        let record = json!({
            "at": at, "now": "2026-10-01T11:00:00Z", "count": 7, "more": 1,
            "holders": [session(0, "a"), session(0, "b"), hold],
        });
        serde_json::from_value(record).expect("a builder's answer")
    }

    #[test]
    fn the_builders_own_slots_count_each_slot_once_and_the_claims_left_out() {
        let mut pool = quiet_pool();
        pool.box_slots = Some(answer("2026-10-01T11:02:45.5000000Z"));
        let expected = protocol::GateBuilderSlots {
            at: Some(utc("2026-10-01T11:02:00Z")),
            taken: 3,
            count: Some(7),
        };
        assert_eq!(remote(&pool).own_slots, Some(expected.clone()));

        let mut unread = answer("2026-10-01T11:02:45.5000000Z");
        unread.unreadable = 2;
        pool.box_slots = Some(unread);
        let with_unread = protocol::GateBuilderSlots {
            taken: 5,
            ..expected
        };
        assert_eq!(
            remote(&pool).own_slots,
            Some(with_unread),
            "claims left unread"
        );
    }

    #[test]
    fn a_rewritten_answer_is_a_new_state_only_in_another_minute() {
        let state = |at: &str| {
            let mut pool = quiet_pool();
            pool.box_slots = Some(answer(at));
            protocol::GateState {
                remote: Some(remote(&pool)),
                ..serde_json::from_str("{}").expect("an empty state")
            }
        };
        let first = state("2026-10-01T11:02:01Z");
        assert!(same_state(&first, &state("2026-10-01T11:02:59Z")));
        assert!(!same_state(&first, &state("2026-10-01T11:03:00Z")));
    }

    #[test]
    fn a_builders_pool_carries_what_the_remote_pool_does() {
        let mut pool = quiet_pool();
        pool.hold = Some(BuilderHold {
            pid: 41,
            since: None,
            repo: None,
            command: None,
            admitted: None,
            still_going: None,
        });
        pool.held_back = vec![HeldBackRun {
            pid: 9,
            behind: Behind::Hold,
            since: None,
            cwd: None,
            command_line: None,
        }];
        pool.box_slots = Some(answer("2026-10-01T11:02:45Z"));
        let wire = remote(&pool);
        let builder = ::gate_state::BuilderPool {
            id: "0123abcd".to_owned(),
            name: None,
            host: None,
            os: None,
            count: 4,
            problem: None,
            routed: true,
            slots: Vec::new(),
            hold: pool.hold,
            held_back: pool.held_back,
            box_slots: pool.box_slots,
        };
        let builder = builder_of(&builder, &RepoFolders::default());
        assert!(builder.hold.is_some() && builder.own_slots.is_some());
        assert_eq!(builder.held_back.len(), 1);
        assert_eq!(builder.hold, wire.hold);
        assert_eq!(builder.held_back, wire.held_back);
        assert_eq!(builder.own_slots, wire.own_slots);
    }

    #[test]
    fn a_ticket_names_the_other_pools_it_waits_for() {
        let mut ticket = queued(5.0);
        ticket.also_pools = vec!["host".to_owned(), "0123abcd".to_owned()];
        let wire = ticket_of(&ticket, &RepoFolders::default());
        assert_eq!(wire.also_pools, ["host", "0123abcd"]);
    }

    #[test]
    fn a_history_run_says_why_it_stayed_and_who_sent_it_back() {
        let mut run = journal_run(RunState::Ok, 7);
        run.not_routed = Some("no pattern".to_owned());
        let back = |reason: &str, host: Option<&str>| FellBack {
            reason: reason.to_owned(),
            host: host.map(str::to_owned),
        };
        run.fell_back = vec![back("full", None), back("busy", Some("box"))];
        let wire = history_run_of(&run);
        assert_eq!(wire.not_routed.as_deref(), Some("no pattern"));
        let attempts: Vec<(&str, Option<&str>)> = wire
            .fell_back
            .iter()
            .map(|attempt| (attempt.reason.as_str(), attempt.host.as_deref()))
            .collect();
        assert_eq!(attempts, [("full", None), ("busy", Some("box"))]);
    }
}
