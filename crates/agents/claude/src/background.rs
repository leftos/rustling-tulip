//! The copies of a session Claude Code's own background host runs: a session
//! moved to the background goes on as a forked copy, and the host keeps an
//! idle spare beside it for the next task. Each has a folder
//! `<Claude home>/jobs/<first 8 characters of its id>/`, made before its
//! Claude starts. A copy's holds a `state.json` naming its full id; a spare's
//! holds none until it takes a task.

use agent_api::hook_vocabulary::HookDetails;
use agent_api::{ResolvedRows, is_plain_id};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// How many characters of a conversation id name its job folder, and name the
/// copy to `claude stop`.
const SHORT_ID_LEN: usize = 8;

/// The job folder of conversation `id` under `claude_home`, and the short id
/// it is named after; `None` for an id that is not plain or is too short.
fn job_folder<'a>(claude_home: &Path, id: &'a str) -> Option<(PathBuf, &'a str)> {
    if !is_plain_id(id) {
        return None;
    }
    let short = id.get(..SHORT_ID_LEN)?;
    Some((claude_home.join("jobs").join(short), short))
}

/// The conversation a `SessionStart` payload starts, when the background host
/// runs it: its job folder is in the Claude home its `transcript_path`
/// (`<home>/projects/<folder>/<id>.jsonl`) lies in.
pub(crate) fn started_copy(body: &Value, details: &HookDetails) -> Option<String> {
    if details.event != "SessionStart" {
        return None;
    }
    let id = details.session_id.as_deref()?;
    let transcript = Path::new(body.get("transcript_path")?.as_str()?);
    if !transcript.is_absolute() {
        return None;
    }
    let (folder, _) = job_folder(transcript.ancestors().nth(3)?, id)?;
    folder.is_dir().then(|| id.to_owned())
}

/// The arguments that stop background copy `id` of a session with rows
/// `rows`: `stop <short id>`, only when the program reports a `version` that
/// knows the verb and the copy's `state.json` names `id` in full. A Claude
/// Code without the verb would send it to the model as a prompt.
pub(crate) fn stop_args(
    id: &str,
    version: Option<&str>,
    rows: &ResolvedRows,
) -> Option<Vec<String>> {
    if !crate::hooks::knows_background_stop(version) {
        return None;
    }
    let (folder, short) = job_folder(&crate::transcripts::claude_home(rows)?, id)?;
    let state = std::fs::read(folder.join("state.json")).ok()?;
    let state: Value = serde_json::from_slice(&state).ok()?;
    (state.get("sessionId")?.as_str()? == id).then(|| vec!["stop".to_owned(), short.to_owned()])
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::hooks::map_hook_event;
    use agent_api::{HookReport, hook_vocabulary};
    use serde_json::json;

    const ID: &str = "8a76770f-d515-450c-ae35-3e5087925cb6";

    /// A version that knows the stop verb.
    const KNOWS: Option<&str> = Some("2.1.348");

    /// The stop arguments for a copy on record, asked of a program that
    /// reports `version`.
    fn stop_args_at(version: Option<&str>) -> Option<Vec<String>> {
        let home = Home::new("version");
        home.job(ID, Some(&json!({"sessionId": ID}).to_string()));
        stop_args(ID, version, &home.rows())
    }

    fn stops() -> Vec<String> {
        vec!["stop".to_owned(), ID[..8].to_owned()]
    }

    #[test]
    fn no_version_stops_nothing() {
        assert_eq!(stop_args_at(None), None);
    }

    #[test]
    fn a_version_before_the_stop_verb_stops_nothing() {
        assert_eq!(stop_args_at(Some("2.1.347")), None);
    }

    #[test]
    fn the_first_version_with_the_stop_verb_stops() {
        assert_eq!(stop_args_at(Some("2.1.348")), Some(stops()));
    }

    #[test]
    fn a_later_minor_version_stops() {
        assert_eq!(stop_args_at(Some("2.2.0")), Some(stops()));
    }

    #[test]
    fn a_later_major_version_without_a_patch_stops() {
        assert_eq!(stop_args_at(Some("3.0")), Some(stops()));
    }

    #[test]
    fn an_unreadable_version_stops_nothing() {
        assert_eq!(stop_args_at(Some("garbage")), None);
    }

    /// A scratch Claude home, removed when dropped.
    struct Home(PathBuf);

    impl Home {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "rt-background-{label}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&path).expect("create the scratch home");
            Self(path)
        }

        /// Makes the job folder of `id`, and its `state.json` holding
        /// `state` when there is one.
        fn job(&self, id: &str, state: Option<&str>) {
            let folder = self.0.join("jobs").join(&id[..8]);
            std::fs::create_dir_all(&folder).expect("create the job folder");
            if let Some(state) = state {
                std::fs::write(folder.join("state.json"), state).expect("write state.json");
            }
        }

        fn transcript(&self, id: &str) -> String {
            let path = self.0.join("projects").join("proj");
            path.join(format!("{id}.jsonl")).display().to_string()
        }

        /// The rows of a session that runs in this home.
        fn rows(&self) -> ResolvedRows {
            let dir = self.0.display().to_string();
            ResolvedRows::new(vec![("CLAUDE_CONFIG_DIR".to_owned(), dir)])
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn start(source: &str, id: &str, transcript: Option<&str>) -> Value {
        let mut body =
            json!({"hook_event_name": "SessionStart", "source": source, "session_id": id});
        if let Some(path) = transcript {
            body["transcript_path"] = json!(path);
        }
        body
    }

    fn mapped(body: &Value) -> HookReport {
        map_hook_event(body, None).expect("a start maps to a report")
    }

    /// What the shared vocabulary alone says about `body`.
    fn plain(body: &Value) -> HookReport {
        hook_vocabulary::map(body).expect("a start maps to a report")
    }

    #[test]
    fn a_startup_with_a_job_folder_reports_only_the_background_copy() {
        let home = Home::new("spare");
        home.job(ID, None);
        let body = start("startup", ID, Some(&home.transcript(ID)));
        assert_eq!(
            mapped(&body),
            HookReport::background_copy_only(ID.to_owned())
        );
    }

    #[test]
    fn another_start_with_a_job_folder_also_reports_the_background_copy() {
        let home = Home::new("copy");
        home.job(ID, Some("{}"));
        for source in ["fork", "resume"] {
            let body = start(source, ID, Some(&home.transcript(ID)));
            let mut expected = plain(&body);
            assert_eq!(expected.conversation_id.as_deref(), Some(ID), "{source}");
            expected.background_copy = Some(ID.to_owned());
            assert_eq!(mapped(&body), expected, "{source}");
        }
    }

    #[test]
    fn a_start_without_a_job_folder_is_no_background_copy() {
        let home = Home::new("no-job");
        for source in ["startup", "fork", "clear", "compact", "resume"] {
            let body = start(source, ID, Some(&home.transcript(ID)));
            assert_eq!(mapped(&body), plain(&body), "{source}");
        }
        // A file under the job's name is no job folder.
        std::fs::create_dir_all(home.0.join("jobs")).expect("create jobs");
        std::fs::write(home.0.join("jobs").join(&ID[..8]), "").expect("write the file");
        let body = start("startup", ID, Some(&home.transcript(ID)));
        assert_eq!(mapped(&body), plain(&body), "a file");
    }

    #[test]
    fn a_start_with_no_usable_path_or_id_is_no_background_copy() {
        let home = Home::new("unusable");
        home.job(ID, None);
        std::fs::create_dir_all(home.0.join("jobs").join("short")).expect("create a short job");
        let root = if cfg!(windows) { "X:\\" } else { "/" };
        let whole = home.transcript(ID);
        let cases = [
            (ID, None),
            (ID, Some("projects/proj/x.jsonl")),
            (ID, Some(root)),
            ("short", Some(whole.as_str())),
            ("8a76770f/../x", Some(whole.as_str())),
            ("", Some(whole.as_str())),
        ];
        for source in ["startup", "fork", "resume"] {
            for (id, transcript) in cases {
                let body = start(source, id, transcript);
                assert_eq!(
                    mapped(&body),
                    plain(&body),
                    "{source} {id:?} {transcript:?}"
                );
            }
        }
    }

    #[test]
    fn another_event_is_no_background_copy() {
        let home = Home::new("other-event");
        home.job(ID, None);
        let mut body = start("startup", ID, Some(&home.transcript(ID)));
        body["hook_event_name"] = json!("Stop");
        assert_eq!(mapped(&body).background_copy, None);
    }

    #[test]
    fn stop_args_need_a_state_file_naming_the_whole_background_id() {
        let named = json!({"sessionId": ID, "state": "working"}).to_string();
        let other = json!({"sessionId": "8a76770f-0000-4000-8000-000000000000"}).to_string();
        let short = json!({"sessionId": &ID[..8]}).to_string();
        let cases = [
            ("named", Some(named.as_str()), true),
            ("other", Some(other.as_str()), false),
            ("short", Some(short.as_str()), false),
            ("no-id", Some("{}"), false),
            ("not-json", Some("sessionId"), false),
            ("missing", None, false),
        ];
        for (label, state, stops) in cases {
            let home = Home::new(label);
            home.job(ID, state);
            let expected = stops.then(|| vec!["stop".to_owned(), ID[..8].to_owned()]);
            assert_eq!(stop_args(ID, KNOWS, &home.rows()), expected, "{label}");
        }
    }

    #[test]
    fn stop_args_read_the_background_job_in_the_rows_home() {
        let named = json!({"sessionId": ID}).to_string();
        let home = Home::new("rows");
        let elsewhere = Home::new("rows-other");
        home.job(ID, Some(&named));
        assert!(stop_args(ID, KNOWS, &home.rows()).is_some());
        assert_eq!(
            stop_args(ID, KNOWS, &elsewhere.rows()),
            None,
            "another home"
        );
        for id in ["", "8a76770", "../../x8a76770f"] {
            assert_eq!(stop_args(id, KNOWS, &home.rows()), None, "{id:?}");
        }
    }
}
