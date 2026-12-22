//! The Claude processes Claude Code itself lists as running: each
//! interactive `claude` writes `<claude home>/sessions/<pid>.json` holding
//! its process id (`pid`), conversation (`sessionId`) and working folder
//! (`cwd`), and keeps it while it runs. The daemon matches these to a shell
//! session by process ancestry, so an agent typed into a shell after a `cd`
//! the shell never reported is still found in the folder it really runs in.
//!
//! A file that does not parse, names no plain conversation id, or names an
//! empty folder is skipped; a file left by a process that has since died is
//! listed like any other, since only the daemon's process table can say it is
//! gone, and no process descends from a dead one.
//!
//! Every file that names a pid is also one of the agent processes the plugin
//! lists, a background copy when its `kind` is `bg`, with its process's
//! creation stamp: on Windows the creation `FILETIME` it records in
//! `procStart`, elsewhere the whole seconds of the epoch milliseconds it
//! records in `startedAt`, each as decimal text or a number.

use std::fs;
use std::path::{Path, PathBuf};

use agent_api::{AgentProcess, ResolvedRows, RunningConversation, is_plain_id};
use serde::{Deserialize, Deserializer};

use crate::transcripts::claude_home;

/// The fields of one `sessions/<pid>.json` the daemon reads.
#[derive(Deserialize)]
struct SessionFile {
    pid: u32,
    #[serde(default, rename = "sessionId")]
    session_id: String,
    #[serde(default)]
    cwd: String,
    /// `bg` for a background copy; `None` when absent or not text.
    #[serde(default, deserialize_with = "text")]
    kind: Option<String>,
    /// The process's creation stamp; `None` when absent or not a number.
    #[serde(default, rename = "procStart", deserialize_with = "stamp")]
    proc_start: Option<u64>,
    /// When the process started, in milliseconds since the epoch; `None`
    /// when absent or not a number.
    #[serde(default, rename = "startedAt", deserialize_with = "stamp")]
    started_at: Option<u64>,
}

impl SessionFile {
    /// The process's creation stamp: `procStart` on Windows, elsewhere
    /// `startedAt` in whole seconds since the epoch.
    fn started(&self) -> Option<u64> {
        if cfg!(windows) {
            self.proc_start
        } else {
            self.started_at.map(|millis| millis / 1000)
        }
    }
}

/// A string field; `None` for anything else, so a value in another form
/// never fails the file.
fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| match value {
        serde_json::Value::String(text) => Some(text),
        _ => None,
    }))
}

/// A stamp written as decimal text or as a number; `None` for anything else,
/// so a stamp in another form never fails the file.
fn stamp<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| match value {
        serde_json::Value::String(text) => text.trim().parse().ok(),
        serde_json::Value::Number(number) => number.as_u64(),
        _ => None,
    }))
}

/// The running Claude processes listed under the Claude home `rows` give.
pub(crate) fn running_conversations(rows: &ResolvedRows) -> Vec<RunningConversation> {
    claude_home(rows).map_or_else(Vec::new, |home| running_in(&home))
}

/// The agent processes listed under the Claude home `rows` give.
pub(crate) fn agent_processes(rows: &ResolvedRows) -> Vec<AgentProcess> {
    claude_home(rows).map_or_else(Vec::new, |home| processes_in(&home))
}

/// The running Claude processes listed in `home`'s `sessions` folder.
fn running_in(home: &Path) -> Vec<RunningConversation> {
    let mut running: Vec<RunningConversation> = session_files(home)
        .into_iter()
        .filter_map(running_one)
        .collect();
    running.sort_by_key(|conversation| conversation.pid);
    running
}

/// The agent processes listed in `home`'s `sessions` folder: every file
/// that parses, a background copy when its kind is `bg`, by pid.
fn processes_in(home: &Path) -> Vec<AgentProcess> {
    let mut listed: Vec<AgentProcess> = session_files(home)
        .into_iter()
        .map(|file| AgentProcess {
            pid: file.pid,
            background: file.kind.as_deref() == Some("bg"),
            started: file.started(),
            conversation_id: file.session_id,
        })
        .collect();
    listed.sort_by_key(|process| process.pid);
    listed
}

/// Every `.json` file in `home`'s `sessions` folder that parses.
fn session_files(home: &Path) -> Vec<SessionFile> {
    let Ok(entries) = fs::read_dir(home.join("sessions")) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| serde_json::from_str(&fs::read_to_string(path).ok()?).ok())
        .collect()
}

/// One session file as a running conversation, when it names a plain id and
/// a folder.
fn running_one(file: SessionFile) -> Option<RunningConversation> {
    let folder = file.cwd.trim();
    if !is_plain_id(&file.session_id) || folder.is_empty() {
        return None;
    }
    Some(RunningConversation {
        pid: file.pid,
        id: file.session_id,
        folder: PathBuf::from(folder),
    })
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::{processes_in, running_in};
    use agent_api::{AgentProcess, RunningConversation};
    use std::fs;
    use std::path::PathBuf;
    use uuid::Uuid;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("rt-running-{}", Uuid::new_v4().simple()));
            fs::create_dir_all(dir.join("sessions")).expect("create the sessions folder");
            Self(dir)
        }

        fn put(&self, name: &str, body: &str) {
            fs::write(self.0.join("sessions").join(name), body).expect("write a session file");
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn lists_each_session_file_with_its_pid_conversation_and_folder() {
        let scratch = Scratch::new();
        scratch.put(
            "44308.json",
            r#"{"pid":44308,"sessionId":"936e1343-afe9-4ae5-a17b-fed4b348b12e","cwd":"D:\\depot\\vcsports","kind":"interactive"}"#,
        );
        scratch.put(
            "12.json",
            r#"{"pid":12,"sessionId":"abc","cwd":"C:\\work"}"#,
        );
        assert_eq!(
            running_in(&scratch.0),
            [
                RunningConversation {
                    pid: 12,
                    id: "abc".into(),
                    folder: PathBuf::from(r"C:\work"),
                },
                RunningConversation {
                    pid: 44308,
                    id: "936e1343-afe9-4ae5-a17b-fed4b348b12e".into(),
                    folder: PathBuf::from(r"D:\depot\vcsports"),
                },
            ]
        );
    }

    #[test]
    fn skips_files_that_do_not_parse_or_name_no_plain_id_or_folder() {
        let scratch = Scratch::new();
        scratch.put("1.json", "not json");
        scratch.put("2.json", r#"{"pid":2,"sessionId":"../x","cwd":"C:\\work"}"#);
        scratch.put("3.json", r#"{"pid":3,"sessionId":"abc","cwd":"  "}"#);
        scratch.put("4.json", r#"{"pid":4,"cwd":"C:\\work"}"#);
        scratch.put("5.abc.key", "a key file beside the session file");
        assert_eq!(running_in(&scratch.0), []);
    }

    #[cfg(windows)]
    #[test]
    fn lists_a_background_file_with_its_creation_stamp() {
        let scratch = Scratch::new();
        scratch.put(
            "700.json",
            r#"{"pid":700,"sessionId":"bg-copy-1","cwd":"C:\\work","kind":"bg","procStart":"134422188100192293","startedAt":1797745210755}"#,
        );
        scratch.put(
            "600.json",
            r#"{"pid":600,"sessionId":"bg-copy-2","cwd":"C:\\work","kind":"bg","procStart":134422188100192000}"#,
        );
        assert_eq!(
            processes_in(&scratch.0),
            [
                AgentProcess {
                    pid: 600,
                    conversation_id: "bg-copy-2".into(),
                    background: true,
                    started: Some(134_422_188_100_192_000),
                },
                AgentProcess {
                    pid: 700,
                    conversation_id: "bg-copy-1".into(),
                    background: true,
                    started: Some(134_422_188_100_192_293),
                },
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_interactive_file_is_listed_as_no_background_copy() {
        let scratch = Scratch::new();
        scratch.put(
            "44.json",
            r#"{"pid":44,"sessionId":"abc","cwd":"C:\\work","kind":"interactive","procStart":"134422188100192293"}"#,
        );
        assert_eq!(
            processes_in(&scratch.0),
            [AgentProcess {
                pid: 44,
                conversation_id: "abc".into(),
                background: false,
                started: Some(134_422_188_100_192_293),
            },]
        );
        assert_eq!(running_in(&scratch.0).len(), 1);
    }

    #[test]
    fn a_file_without_a_creation_stamp_is_listed_without_one() {
        let scratch = Scratch::new();
        scratch.put(
            "45.json",
            r#"{"pid":45,"sessionId":"bg-a","cwd":"C:\\work","kind":"bg"}"#,
        );
        scratch.put(
            "46.json",
            r#"{"pid":46,"sessionId":"bg-b","cwd":"C:\\work","kind":"bg","procStart":"soon"}"#,
        );
        scratch.put("47.json", r#"{"pid":47}"#);
        assert_eq!(
            processes_in(&scratch.0),
            [
                AgentProcess {
                    pid: 45,
                    conversation_id: "bg-a".into(),
                    background: true,
                    started: None,
                },
                AgentProcess {
                    pid: 46,
                    conversation_id: "bg-b".into(),
                    background: true,
                    started: None,
                },
                AgentProcess {
                    pid: 47,
                    conversation_id: String::new(),
                    background: false,
                    started: None,
                },
            ]
        );
        assert_eq!(running_in(&scratch.0).len(), 2);
    }

    #[cfg(not(windows))]
    #[test]
    fn lists_a_background_file_with_its_start_in_whole_seconds() {
        let scratch = Scratch::new();
        scratch.put(
            "700.json",
            r#"{"pid":700,"sessionId":"bg-copy-1","cwd":"/work","kind":"bg","procStart":"Mon Dec 21 16:40:10 2026","startedAt":1797745210755}"#,
        );
        scratch.put(
            "600.json",
            r#"{"pid":600,"sessionId":"bg-copy-2","cwd":"/work","kind":"bg","startedAt":"1797745210000"}"#,
        );
        assert_eq!(
            processes_in(&scratch.0),
            [
                AgentProcess {
                    pid: 600,
                    conversation_id: "bg-copy-2".into(),
                    background: true,
                    started: Some(1_797_745_210),
                },
                AgentProcess {
                    pid: 700,
                    conversation_id: "bg-copy-1".into(),
                    background: true,
                    started: Some(1_797_745_210),
                },
            ]
        );
    }

    #[test]
    fn a_kind_that_is_not_text_reads_as_none() {
        let scratch = Scratch::new();
        scratch.put(
            "48.json",
            r#"{"pid":48,"sessionId":"abc","cwd":"C:\\work","kind":7}"#,
        );
        assert_eq!(
            processes_in(&scratch.0),
            [AgentProcess {
                pid: 48,
                conversation_id: "abc".into(),
                background: false,
                started: None,
            }]
        );
        assert_eq!(running_in(&scratch.0).len(), 1);
    }

    #[test]
    fn a_home_with_no_sessions_folder_lists_none() {
        let dir = std::env::temp_dir().join(format!("rt-running-none-{}", Uuid::new_v4().simple()));
        assert_eq!(running_in(&dir), []);
    }
}
