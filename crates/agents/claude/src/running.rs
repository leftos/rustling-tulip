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

use std::fs;
use std::path::{Path, PathBuf};

use agent_api::{ResolvedRows, RunningConversation, is_plain_id};
use serde::Deserialize;

use crate::transcripts::claude_home;

/// The fields of one `sessions/<pid>.json` the daemon reads.
#[derive(Deserialize)]
struct SessionFile {
    pid: u32,
    #[serde(rename = "sessionId")]
    session_id: String,
    cwd: String,
}

/// The running Claude processes listed under the Claude home `rows` give.
pub(crate) fn running_conversations(rows: &ResolvedRows) -> Vec<RunningConversation> {
    claude_home(rows).map_or_else(Vec::new, |home| running_in(&home))
}

/// The running Claude processes listed in `home`'s `sessions` folder.
fn running_in(home: &Path) -> Vec<RunningConversation> {
    let Ok(entries) = fs::read_dir(home.join("sessions")) else {
        return Vec::new();
    };
    let mut running: Vec<RunningConversation> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| read_one(&path))
        .collect();
    running.sort_by_key(|conversation| conversation.pid);
    running
}

/// One session file, when it parses and names a plain id and a folder.
fn read_one(path: &Path) -> Option<RunningConversation> {
    let text = fs::read_to_string(path).ok()?;
    let file: SessionFile = serde_json::from_str(&text).ok()?;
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
    use super::running_in;
    use agent_api::RunningConversation;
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

    #[test]
    fn a_home_with_no_sessions_folder_lists_none() {
        let dir = std::env::temp_dir().join(format!("rt-running-none-{}", Uuid::new_v4().simple()));
        assert_eq!(running_in(&dir), []);
    }
}
