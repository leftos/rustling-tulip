//! What the gate's files say about its builders that `gate-state` does not report.

use std::io::ErrorKind;
use std::path::Path;

use serde_json::{Map, Value};
use tracing::debug;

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

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use serde_json::{Value, json};

    use super::super::{RepoFolders, claim_of};
    use super::remote_host_name;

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
}
