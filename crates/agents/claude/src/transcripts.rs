//! Claude Code conversation transcripts on disk.
//!
//! Claude Code writes each conversation to
//! `<claude home>/projects/<encoded cwd>/<conversation id>.jsonl`. This module
//! finds the transcripts a session in a given working directory may have
//! written during a time window, so a session that ended unexpectedly can be
//! offered back to the user as `claude --resume <conversation id>`.

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirEntry, File};
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Path, PathBuf};

use crate::home;
use agent_api::{ConversationQuery, FoundConversation, ResolvedRows, is_plain_id};
use chrono::{DateTime, Utc};
use claude_accounts::resolve_config_home;
use serde_json::Value;
use tracing::debug;

/// How many lines of a transcript are read looking for its cwd and title.
const HEAD_SCAN_LINES: usize = 200;
/// Longest title, in characters, including the trailing ellipsis.
const TITLE_MAX_CHARS: usize = 80;
/// The most conversations a window search answers.
const CANDIDATE_LIMIT: usize = 5;
/// The variable that moves Claude Code's home.
pub(crate) const CONFIG_DIR_VAR: &str = "CLAUDE_CONFIG_DIR";

/// The conversations Claude Code recorded for `query`'s folder: the known
/// id's own when the query names one and its transcript is there, else the
/// window's newest few. A query with neither, or no Claude home, finds none.
pub(crate) fn find_conversations(query: &ConversationQuery<'_>) -> Vec<FoundConversation> {
    match claude_home(query.rows) {
        Some(home) => find_in(&home, query),
        None => Vec::new(),
    }
}

/// [`find_conversations`] under `claude_home`.
fn find_in(claude_home: &Path, query: &ConversationQuery<'_>) -> Vec<FoundConversation> {
    let folder = query.folder.to_string_lossy();
    if let Some(id) = query.known_id {
        return known_conversation(claude_home, &folder, id)
            .into_iter()
            .collect();
    }
    match query.window {
        Some((start, end)) => candidates(claude_home, &folder, start, end, CANDIDATE_LIMIT),
        None => Vec::new(),
    }
}

/// Claude Code's config home for a session whose rows are `rows`, as its child sees it: the
/// resolver's config home ([`resolve_config_home`]) in the child's environment ([`home::child_env`]),
/// so `CLAUDE_CONFIG_DIR` when set, else `<home>/.claude` with home `USERPROFILE` on Windows when set, else the OS
/// home. Empty rows give the daemon's own config home. `None` when no home is found or `CLAUDE_CONFIG_DIR` is
/// relative.
pub(crate) fn claude_home(rows: &ResolvedRows) -> Option<PathBuf> {
    claude_home_with(rows, |name: &str| std::env::var_os(name), home::os_home)
}

/// [`claude_home`] over the daemon's `process` environment and the OS home `os_home`.
fn claude_home_with(
    rows: &ResolvedRows,
    process: impl Fn(&str) -> Option<OsString>,
    os_home: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let env = home::child_env_with(rows, process).ok()?;
    resolve_config_home(env, os_home)
}

/// The folder name Claude Code files a working directory's transcripts under:
/// every character outside `[A-Za-z0-9-]` becomes `-`, with no collapsing of
/// runs and no case change (`D:\rustling-tulip` → `D--rustling-tulip`).
#[must_use]
pub fn encode_project_dir(cwd: &str) -> String {
    cwd.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// The transcripts recorded for `cwd` whose files were modified within
/// `[window_start, window_end]`, newest first, at most `limit` of them.
///
/// Only top-level `*.jsonl` files count (subfolders hold subagent
/// transcripts), and only those whose first recorded `cwd` is `cwd` itself:
/// distinct directories can encode to the same folder name. A missing folder
/// yields no candidates; unreadable files and malformed lines are skipped.
fn candidates(
    claude_home: &Path,
    cwd: &str,
    window_start: DateTime<Utc>,
    window_end: DateTime<Utc>,
    limit: usize,
) -> Vec<FoundConversation> {
    let dir = project_dir(claude_home, cwd);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) => {
            if err.kind() != ErrorKind::NotFound {
                debug!(dir = %dir.display(), error = %err, "transcripts: cannot list project folder");
            }
            return Vec::new();
        }
    };
    let mut found: Vec<FoundConversation> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| candidate_from_entry(&entry, cwd, window_start, window_end))
        .collect();
    found.sort_by(|a, b| {
        b.last_active
            .cmp(&a.last_active)
            .then_with(|| a.id.cmp(&b.id))
    });
    found.truncate(limit);
    found
}

/// Whether Claude Code holds a transcript `id` for `cwd`. An `id` that is not
/// a plain file-name stem (a path separator, `..`) is never found.
fn transcript_exists(claude_home: &Path, cwd: &str, id: &str) -> bool {
    is_plain_id(id)
        && project_dir(claude_home, cwd)
            .join(format!("{id}.jsonl"))
            .is_file()
}

/// The transcript `id` recorded for `cwd`, with its modified time and title,
/// when [`transcript_exists`] finds it.
fn known_conversation(claude_home: &Path, cwd: &str, id: &str) -> Option<FoundConversation> {
    if !transcript_exists(claude_home, cwd, id) {
        return None;
    }
    let path = project_dir(claude_home, cwd).join(format!("{id}.jsonl"));
    let last_active: DateTime<Utc> = fs::metadata(&path).ok()?.modified().ok()?.into();
    let title = scan_head(&path).and_then(|head| head.summary.or(head.first_user));
    Some(FoundConversation {
        id: id.to_owned(),
        last_active,
        title,
    })
}

/// The folder Claude Code files `cwd`'s transcripts in under `claude_home`.
pub(crate) fn project_dir(claude_home: &Path, cwd: &str) -> PathBuf {
    claude_home.join("projects").join(encode_project_dir(cwd))
}

/// The transcript of conversation `id` for a session started in `folder`,
/// under the Claude home its rows `rows` give it. An `id` that is not a plain
/// file-name stem (a path separator, `..`) has none, and so does a session
/// with no Claude home.
pub(crate) fn transcript_path(folder: &Path, id: &str, rows: &ResolvedRows) -> Option<PathBuf> {
    if !is_plain_id(id) {
        return None;
    }
    let home = claude_home(rows)?;
    Some(project_dir(&home, &folder.to_string_lossy()).join(format!("{id}.jsonl")))
}

/// The folder Claude Code writes the subagents of the conversation whose
/// main transcript is `transcript` in: `<id>/subagents/` beside `<id>.jsonl`.
pub(crate) fn subagents_dir(transcript: &Path) -> PathBuf {
    let stem = transcript.file_stem().unwrap_or_default();
    transcript.with_file_name(stem).join("subagents")
}

/// The transcript of subagent `agent_id`, which conversation `id` launched
/// for a session started in `folder` under the Claude home its rows `rows`
/// give it. An id that is not a plain file-name stem (a path separator, `..`)
/// has none, and so does a session with no Claude home.
pub(crate) fn subagent_transcript_path(
    folder: &Path,
    id: &str,
    agent_id: &str,
    rows: &ResolvedRows,
) -> Option<PathBuf> {
    if !is_plain_id(agent_id) {
        return None;
    }
    let transcript = transcript_path(folder, id, rows)?;
    Some(subagents_dir(&transcript).join(format!("agent-{agent_id}.jsonl")))
}

fn candidate_from_entry(
    entry: &DirEntry,
    cwd: &str,
    window_start: DateTime<Utc>,
    window_end: DateTime<Utc>,
) -> Option<FoundConversation> {
    let path = entry.path();
    if path.extension().and_then(OsStr::to_str) != Some("jsonl") {
        return None;
    }
    let meta = entry.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let last_active: DateTime<Utc> = meta.modified().ok()?.into();
    if last_active < window_start || last_active > window_end {
        return None;
    }
    let id = path.file_stem()?.to_str()?.to_owned();
    let head = scan_head(&path)?;
    if cwd_key(head.cwd.as_deref()?) != cwd_key(cwd) {
        return None;
    }
    Some(FoundConversation {
        id,
        last_active,
        title: head.summary.or(head.first_user),
    })
}

/// A path compared the way Windows treats it: case-insensitive, `/` and `\`
/// alike, a trailing separator ignored.
fn cwd_key(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// What the first lines of a transcript say about it.
#[derive(Default)]
struct Head {
    cwd: Option<String>,
    summary: Option<String>,
    first_user: Option<String>,
}

impl Head {
    fn absorb(&mut self, value: &Value) {
        if self.cwd.is_none() {
            self.cwd = value.get("cwd").and_then(Value::as_str).map(str::to_owned);
        }
        match value.get("type").and_then(Value::as_str) {
            Some("summary") if self.summary.is_none() => {
                self.summary = value
                    .get("summary")
                    .and_then(Value::as_str)
                    .and_then(tidy_title);
            }
            Some("user") if self.first_user.is_none() && !is_meta(value) => {
                self.first_user = user_text(value)
                    .filter(|text| !is_command_noise(text))
                    .and_then(tidy_title);
            }
            _ => {}
        }
    }

    fn is_complete(&self) -> bool {
        self.cwd.is_some() && self.summary.is_some()
    }
}

fn scan_head(path: &Path) -> Option<Head> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            debug!(path = %path.display(), error = %err, "transcripts: cannot open transcript");
            return None;
        }
    };
    let mut reader = BufReader::new(file);
    let mut head = Head::default();
    let mut line = Vec::new();
    for _ in 0..HEAD_SCAN_LINES {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(err) => {
                debug!(path = %path.display(), error = %err, "transcripts: read failed mid-transcript");
                break;
            }
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&line) {
            head.absorb(&value);
        }
        if head.is_complete() {
            break;
        }
    }
    Some(head)
}

/// Prefixes of the user messages Claude Code writes for slash commands and
/// their local output, which say nothing about the conversation.
const COMMAND_NOISE_PREFIXES: [&str; 5] = [
    "<command-name>",
    "<command-message>",
    "<local-command-stdout>",
    "<local-command-caveat>",
    "Caveat:",
];

/// A transcript line Claude Code marks `"isMeta": true`: context it injected,
/// not something the user typed.
pub(crate) fn is_meta(value: &Value) -> bool {
    value.get("isMeta").and_then(Value::as_bool) == Some(true)
}

pub(crate) fn is_command_noise(text: &str) -> bool {
    let text = text.trim_start();
    COMMAND_NOISE_PREFIXES
        .iter()
        .any(|prefix| text.starts_with(prefix))
}

/// A user message's text: its `content` when that is a string, else the first
/// `text` part of a content array.
fn user_text(value: &Value) -> Option<&str> {
    let content = value.get("message")?.get("content")?;
    if let Some(text) = content.as_str() {
        return Some(text);
    }
    content
        .as_array()?
        .iter()
        .find(|part| part.get("type").and_then(Value::as_str) == Some("text"))?
        .get("text")?
        .as_str()
}

/// Whitespace collapsed to single spaces, cut to [`TITLE_MAX_CHARS`] with `…`.
/// Blank text is no title.
fn tidy_title(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() <= TITLE_MAX_CHARS {
        return Some(collapsed);
    }
    let mut cut: String = collapsed.chars().take(TITLE_MAX_CHARS - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    Some(cut)
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert scratch setup preconditions with expect for clear failure messages"
)]
mod tests {
    use super::{
        candidates, claude_home_with, encode_project_dir, find_in, known_conversation, project_dir,
        subagent_transcript_path, subagents_dir, transcript_exists, transcript_path,
    };
    use agent_api::{ConversationQuery, FoundConversation, ResolvedRows};
    use chrono::{DateTime, Duration, TimeZone, Utc};
    use serde_json::{Value, json};
    use std::ffi::OsString;
    use std::fs::{self, File};
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;
    use uuid::Uuid;

    /// RAII scratch Claude home under the OS temp root. Drop removes the tree.
    struct Scratch {
        path: PathBuf,
    }

    impl Scratch {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "rt-transcripts-{label}-{}",
                Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&path).expect("create scratch dir");
            Self { path }
        }

        fn home(&self) -> &Path {
            &self.path
        }

        /// Writes `projects/<encoded cwd>/<name>` with one JSON value a line,
        /// modified at `modified`.
        fn transcript(&self, cwd: &str, name: &str, lines: &[Value], modified: DateTime<Utc>) {
            let mut body = String::new();
            for line in lines {
                body.push_str(&line.to_string());
                body.push('\n');
            }
            self.raw_transcript(cwd, name, body.as_bytes(), modified);
        }

        fn raw_transcript(&self, cwd: &str, name: &str, body: &[u8], modified: DateTime<Utc>) {
            let path = self
                .path
                .join("projects")
                .join(encode_project_dir(cwd))
                .join(name);
            fs::create_dir_all(path.parent().expect("transcript has a parent"))
                .expect("create project folder");
            fs::write(&path, body).expect("write transcript");
            File::options()
                .write(true)
                .open(&path)
                .expect("reopen transcript")
                .set_modified(SystemTime::from(modified))
                .expect("set transcript mtime");
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    const CWD: &str = r"D:\proj";

    fn at(hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, 27, hour, 0, 0)
            .single()
            .expect("valid time")
    }

    fn user(cwd: &str, content: &str) -> Value {
        json!({"type": "user", "cwd": cwd, "message": {"role": "user", "content": content}})
    }

    fn all(home: &Path, cwd: &str) -> Vec<FoundConversation> {
        candidates(home, cwd, at(0), at(23), usize::MAX)
    }

    fn ids(found: &[FoundConversation]) -> Vec<&str> {
        found.iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn encode_project_dir_matches_claude_folder_names() {
        assert_eq!(encode_project_dir(r"D:\"), "D--");
        assert_eq!(encode_project_dir(r"D:\in-the-sky"), "D--in-the-sky");
        assert_eq!(
            encode_project_dir(r"D:\rustling-tulip"),
            "D--rustling-tulip"
        );
        assert_eq!(
            encode_project_dir(r"C:\Users\lefto\My Proj.v2"),
            "C--Users-lefto-My-Proj-v2"
        );
        assert_eq!(encode_project_dir(r"\\host\share\x"), "--host-share-x");
    }

    /// An absolute folder on this platform.
    fn absolute(name: &str) -> PathBuf {
        let root = if cfg!(windows) { r"X:\" } else { "/" };
        Path::new(root).join(name)
    }

    /// A process environment of `pairs`, every other variable unset.
    fn process_of<'a>(
        pairs: &'a [(&'static str, PathBuf)],
    ) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone().into_os_string())
        }
    }

    /// Rows that set `CLAUDE_CONFIG_DIR` to `dir`.
    fn config_dir_row(dir: &str) -> ResolvedRows {
        ResolvedRows::new(vec![("CLAUDE_CONFIG_DIR".to_string(), dir.to_string())])
    }

    #[test]
    fn claude_home_with_takes_the_process_config_dir_then_the_os_home() {
        let no_rows = ResolvedRows::default();
        let cfg = absolute("cfg");
        let os = absolute("os");
        let process = [("CLAUDE_CONFIG_DIR", cfg.clone())];
        assert_eq!(
            claude_home_with(&no_rows, process_of(&process), || Some(os.clone())),
            Some(cfg)
        );
        assert_eq!(
            claude_home_with(&no_rows, process_of(&[]), || Some(os.clone())),
            Some(os.join(".claude"))
        );
        assert_eq!(claude_home_with(&no_rows, process_of(&[]), || None), None);
    }

    #[test]
    fn claude_home_with_a_config_dir_row_beats_the_process_value() {
        let session = Scratch::new("row-home");
        let daemon = Scratch::new("env-home");
        session.transcript(CWD, "mine.jsonl", &[user(CWD, "hi")], at(10));
        daemon.transcript(CWD, "other.jsonl", &[user(CWD, "hi")], at(10));
        let process = [("CLAUDE_CONFIG_DIR", daemon.home().to_path_buf())];
        let rows = ResolvedRows::new(vec![(
            "claude_config_dir".to_string(),
            session.home().display().to_string(),
        )]);

        let find = |rows: &ResolvedRows, known_id: Option<&str>| {
            let home =
                claude_home_with(rows, process_of(&process), || None).expect("a Claude home");
            let query = ConversationQuery {
                folder: Path::new(CWD),
                window: Some((at(0), at(23))),
                known_id,
                rows,
            };
            find_in(&home, &query)
        };

        assert_eq!(ids(&find(&rows, None)), ["mine"]);
        assert_eq!(ids(&find(&rows, Some("mine"))), ["mine"]);
        assert_eq!(ids(&find(&rows, Some("other"))), [] as [&str; 0]);
        assert_eq!(ids(&find(&ResolvedRows::default(), None)), ["other"]);
    }

    #[test]
    fn claude_home_with_an_empty_config_dir_row_means_unset() {
        let process = [("CLAUDE_CONFIG_DIR", absolute("cfg"))];
        let os = absolute("os");
        assert_eq!(
            claude_home_with(&config_dir_row(""), process_of(&process), || Some(
                os.clone()
            )),
            Some(os.join(".claude")),
            "an empty row hides the daemon's variable from the child, which then uses its default home"
        );
    }

    #[test]
    fn claude_home_with_a_relative_config_dir_has_no_home() {
        let os = || Some(absolute("os"));
        assert_eq!(
            claude_home_with(&config_dir_row("relative"), process_of(&[]), os),
            None
        );
        let process = [("CLAUDE_CONFIG_DIR", PathBuf::from("relative"))];
        assert_eq!(
            claude_home_with(&ResolvedRows::default(), process_of(&process), os),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn claude_home_with_reads_user_profile_before_the_os_home() {
        let profile = absolute("profile");
        let process = [("USERPROFILE", profile.clone())];
        assert_eq!(
            claude_home_with(&ResolvedRows::default(), process_of(&process), || Some(
                absolute("os")
            )),
            Some(profile.join(".claude"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn claude_home_with_a_config_dir_row_beats_user_profile() {
        let cfg = absolute("cfg");
        let process = [("USERPROFILE", absolute("profile"))];
        assert_eq!(
            claude_home_with(
                &config_dir_row(&cfg.display().to_string()),
                process_of(&process),
                || Some(absolute("os"))
            ),
            Some(cfg)
        );
    }

    #[test]
    fn window_keeps_only_transcripts_modified_inside_it() {
        let scratch = Scratch::new("window");
        let line = [user(CWD, "hi")];
        scratch.transcript(CWD, "before.jsonl", &line, at(9) - Duration::seconds(1));
        scratch.transcript(CWD, "start.jsonl", &line, at(9));
        scratch.transcript(CWD, "inside.jsonl", &line, at(10));
        scratch.transcript(CWD, "end.jsonl", &line, at(11));
        scratch.transcript(CWD, "after.jsonl", &line, at(11) + Duration::seconds(1));

        let found = candidates(scratch.home(), CWD, at(9), at(11), usize::MAX);

        assert_eq!(ids(&found), ["end", "inside", "start"]);
        assert_eq!(found[1].last_active, at(10));
    }

    #[test]
    fn transcript_recorded_for_another_cwd_is_rejected() {
        let scratch = Scratch::new("mismatch");
        // `D:\a b` and `D:\a-b` both encode to `D--a-b`.
        scratch.transcript(r"D:\a-b", "other.jsonl", &[user(r"D:\a b", "hi")], at(10));
        scratch.transcript(r"D:\a-b", "mine.jsonl", &[user(r"D:\a-b", "hi")], at(10));
        scratch.transcript(
            r"D:\a-b",
            "no-cwd.jsonl",
            &[json!({"type": "summary", "summary": "s"})],
            at(10),
        );

        assert_eq!(ids(&all(scratch.home(), r"D:\a-b")), ["mine"]);
    }

    #[test]
    fn cwd_compare_ignores_case_separators_and_trailing_separator() {
        let scratch = Scratch::new("root");
        scratch.transcript(r"D:\", "root.jsonl", &[user("d:/", "hi")], at(10));
        scratch.transcript(r"D:\Proj", "proj.jsonl", &[user("d:/proj/", "hi")], at(10));

        assert_eq!(ids(&all(scratch.home(), r"D:\")), ["root"]);
        assert_eq!(ids(&all(scratch.home(), r"D:\Proj")), ["proj"]);
    }

    #[test]
    fn subfolder_transcripts_are_ignored() {
        let scratch = Scratch::new("subfolder");
        scratch.transcript(CWD, "top.jsonl", &[user(CWD, "hi")], at(10));
        scratch.transcript(
            CWD,
            "top/subagents/agent-1.jsonl",
            &[user(CWD, "hi")],
            at(10),
        );
        scratch.transcript(CWD, "notes.txt", &[user(CWD, "hi")], at(10));

        assert_eq!(ids(&all(scratch.home(), CWD)), ["top"]);
    }

    #[test]
    fn summary_is_preferred_over_first_user_message() {
        let scratch = Scratch::new("summary");
        let lines = [
            user(CWD, "first question"),
            json!({"type": "summary", "summary": "  Fix the   login bug "}),
        ];
        scratch.transcript(CWD, "s.jsonl", &lines, at(10));
        scratch.transcript(
            CWD,
            "u.jsonl",
            &[user(CWD, "  first\n\tquestion  ")],
            at(11),
        );

        let found = all(scratch.home(), CWD);

        assert_eq!(found[0].title.as_deref(), Some("first question"));
        assert_eq!(found[1].title.as_deref(), Some("Fix the login bug"));
    }

    #[test]
    fn array_content_user_message_uses_its_first_text_part() {
        let scratch = Scratch::new("array");
        let lines = [
            json!({"type": "user", "cwd": CWD, "message": {"content": [
                {"type": "tool_result", "content": "ignored"}
            ]}}),
            json!({"type": "user", "cwd": CWD, "message": {"content": [
                {"type": "image"},
                {"type": "text", "text": "look at this"},
                {"type": "text", "text": "and this"}
            ]}}),
        ];
        scratch.transcript(CWD, "a.jsonl", &lines, at(10));

        assert_eq!(
            all(scratch.home(), CWD)[0].title.as_deref(),
            Some("look at this")
        );
    }

    fn title_of(lines: &[Value]) -> Option<String> {
        let scratch = Scratch::new("noise");
        scratch.transcript(CWD, "n.jsonl", lines, at(10));
        all(scratch.home(), CWD)[0].title.clone()
    }

    #[test]
    fn meta_user_messages_are_skipped_for_the_title() {
        let lines = [
            json!({"type": "user", "cwd": CWD, "isMeta": true,
                   "message": {"content": "injected context"}}),
            user(CWD, "the real question"),
        ];
        assert_eq!(title_of(&lines).as_deref(), Some("the real question"));
    }

    #[test]
    fn command_noise_string_contents_are_skipped_for_the_title() {
        for noise in [
            "<command-name>/clear</command-name>",
            "<command-message>clear</command-message>",
            "<local-command-stdout></local-command-stdout>",
            "<local-command-caveat>Caveat: generated</local-command-caveat>",
            "Caveat: The messages below were generated by the user",
        ] {
            let lines = [user(CWD, noise), user(CWD, "after the noise")];
            assert_eq!(
                title_of(&lines).as_deref(),
                Some("after the noise"),
                "{noise} is skipped"
            );
        }
    }

    #[test]
    fn command_noise_first_text_part_is_skipped_for_the_title() {
        let lines = [
            json!({"type": "user", "cwd": CWD, "message": {"content": [
                {"type": "text", "text": "<command-name>/model</command-name>"}
            ]}}),
            json!({"type": "user", "cwd": CWD, "message": {"content": [
                {"type": "text", "text": "Caveat: local output"}
            ]}}),
            json!({"type": "user", "cwd": CWD, "message": {"content": [
                {"type": "text", "text": "array question"}
            ]}}),
        ];
        assert_eq!(title_of(&lines).as_deref(), Some("array question"));
    }

    #[test]
    fn only_noise_leaves_no_title() {
        let lines = [
            user(CWD, "<command-name>/clear</command-name>"),
            json!({"type": "user", "cwd": CWD, "isMeta": true, "message": {"content": "x"}}),
        ];
        assert_eq!(title_of(&lines), None);
    }

    #[test]
    fn known_conversation_reports_mtime_and_title() {
        let scratch = Scratch::new("known");
        scratch.transcript(CWD, "abc.jsonl", &[user(CWD, "hello there")], at(10));

        let found = known_conversation(scratch.home(), CWD, "abc").expect("found");

        assert_eq!(found.id, "abc");
        assert_eq!(found.last_active, at(10));
        assert_eq!(found.title.as_deref(), Some("hello there"));
        assert_eq!(known_conversation(scratch.home(), CWD, "missing"), None);
    }

    #[test]
    fn long_title_is_cut_to_eighty_chars_with_ellipsis() {
        let scratch = Scratch::new("cut");
        let long = "é".repeat(100);
        scratch.transcript(CWD, "long.jsonl", &[user(CWD, &long)], at(10));

        let title = all(scratch.home(), CWD)[0].title.clone().expect("title");

        assert_eq!(title.chars().count(), 80);
        assert_eq!(title, format!("{}…", "é".repeat(79)));
    }

    #[test]
    fn candidates_are_newest_first_and_limited() {
        let scratch = Scratch::new("sort");
        for (name, hour) in [("a", 10), ("b", 12), ("c", 11), ("d", 9)] {
            scratch.transcript(CWD, &format!("{name}.jsonl"), &[user(CWD, "hi")], at(hour));
        }

        let found = candidates(scratch.home(), CWD, at(0), at(23), 3);

        assert_eq!(ids(&found), ["b", "c", "a"]);
    }

    #[test]
    fn missing_project_folder_yields_nothing() {
        let scratch = Scratch::new("missing");

        assert_eq!(all(scratch.home(), CWD), [] as [FoundConversation; 0]);
        assert!(!transcript_exists(scratch.home(), CWD, "abc"));
    }

    #[test]
    fn transcript_exists_finds_only_plain_ids_in_the_cwd_folder() {
        let scratch = Scratch::new("exists");
        scratch.transcript(CWD, "abc-1.jsonl", &[user(CWD, "hi")], at(10));
        scratch.transcript(r"D:\other", "xyz.jsonl", &[user(r"D:\other", "hi")], at(10));

        assert!(transcript_exists(scratch.home(), CWD, "abc-1"));
        assert!(!transcript_exists(scratch.home(), CWD, "xyz"));
        assert!(!transcript_exists(scratch.home(), CWD, r"..\D--other\xyz"));
        assert!(!transcript_exists(scratch.home(), CWD, ""));
    }

    #[test]
    fn project_dir_is_the_encoded_cwd_under_projects() {
        assert_eq!(
            project_dir(Path::new("/h"), CWD),
            Path::new("/h").join("projects").join("D--proj")
        );
    }

    #[test]
    fn transcript_path_uses_the_session_config_dir_row() {
        let rows = config_dir_row(&absolute("cfg").display().to_string());

        assert_eq!(
            transcript_path(Path::new(CWD), "abc-1", &rows),
            Some(project_dir(&absolute("cfg"), CWD).join("abc-1.jsonl"))
        );
    }

    #[test]
    fn transcript_path_rejects_ids_that_are_not_plain() {
        let rows = config_dir_row(&absolute("cfg").display().to_string());

        for id in [r"..\x", "../x", "a/b", ""] {
            assert_eq!(transcript_path(Path::new(CWD), id, &rows), None, "{id:?}");
        }
    }

    #[test]
    fn subagent_transcript_path_honours_the_config_dir_row() {
        let rows = config_dir_row(&absolute("cfg").display().to_string());
        let main = project_dir(&absolute("cfg"), CWD).join("abc-1.jsonl");

        assert_eq!(
            subagent_transcript_path(Path::new(CWD), "abc-1", "a1b2", &rows),
            Some(subagents_dir(&main).join("agent-a1b2.jsonl"))
        );
    }

    #[test]
    fn subagent_transcript_path_rejects_ids_that_are_not_plain() {
        let rows = config_dir_row(&absolute("cfg").display().to_string());

        for id in [r"..\x", "../x", "a/b", ""] {
            assert_eq!(
                subagent_transcript_path(Path::new(CWD), id, "a1b2", &rows),
                None,
                "conversation id {id:?}"
            );
            assert_eq!(
                subagent_transcript_path(Path::new(CWD), "abc-1", id, &rows),
                None,
                "agent id {id:?}"
            );
        }
    }

    #[test]
    fn garbage_lines_are_skipped() {
        let scratch = Scratch::new("garbage");
        let mut body = b"not json\n\n[1, 2]\n\xff\xfe broken utf8\n{\"type\": \"user\"\n".to_vec();
        body.extend_from_slice(format!("{}\r\n", user(CWD, "real question")).as_bytes());
        scratch.raw_transcript(CWD, "g.jsonl", &body, at(10));
        scratch.raw_transcript(CWD, "empty.jsonl", b"", at(10));

        let found = all(scratch.home(), CWD);

        assert_eq!(ids(&found), ["g"]);
        assert_eq!(found[0].title.as_deref(), Some("real question"));
    }
}
