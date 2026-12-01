//! A followed dispatch run's or subagent's transcript and the log it draws:
//! each answer, note and tool call in order, a call's output cut to its
//! first lines until clicked and a shell call's leading `cd` folded into a
//! short directory. The model is plain Rust, so every rule is unit-tested;
//! `RootView` keeps one per followed run or subagent and draws its rows
//! (`transcript_log_view.rs`).

use protocol::{ChatEntry, ToolOutcome, TranscriptSource};

use crate::answer_docs::AnswerDocs;
use crate::chat::ChatLog;
use crate::chat_view::ChatRows;
use crate::links::IssueContext;
use crate::shell_lines::{self, ShellFamily};

/// What a followed transcript is of, as a client keys what it holds: the
/// native twin of [`TranscriptSource`], without its `Unknown`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum TranscriptKey {
    /// Dispatch run `0`.
    Run(String),
    /// Subagent `agent_id` of session `session_id`.
    Subagent {
        session_id: String,
        agent_id: String,
    },
    /// Subagent `agent_id` of dispatch run `run_id`.
    RunSubagent { run_id: String, agent_id: String },
}

impl TranscriptKey {
    /// The key of `source`; `None` for a source this build does not know.
    pub(crate) fn from_source(source: &TranscriptSource) -> Option<Self> {
        match source {
            TranscriptSource::DispatchRun { run_id } => Some(Self::Run(run_id.clone())),
            TranscriptSource::Subagent {
                session_id,
                agent_id,
            } => Some(Self::Subagent {
                session_id: session_id.clone(),
                agent_id: agent_id.clone(),
            }),
            TranscriptSource::RunSubagent { run_id, agent_id } => Some(Self::RunSubagent {
                run_id: run_id.clone(),
                agent_id: agent_id.clone(),
            }),
            TranscriptSource::Unknown => None,
        }
    }

    /// The source a follow of this key names on the wire.
    pub(crate) fn to_source(&self) -> TranscriptSource {
        match self {
            Self::Run(run_id) => TranscriptSource::DispatchRun {
                run_id: run_id.clone(),
            },
            Self::Subagent {
                session_id,
                agent_id,
            } => TranscriptSource::Subagent {
                session_id: session_id.clone(),
                agent_id: agent_id.clone(),
            },
            Self::RunSubagent { run_id, agent_id } => TranscriptSource::RunSubagent {
                run_id: run_id.clone(),
                agent_id: agent_id.clone(),
            },
        }
    }
}

/// The transcript a client holds of one followed run or subagent: its rows
/// under a chat log's rules, its answers' parsed documents, and whether the
/// run ended.
#[derive(Default)]
pub(crate) struct Transcript {
    pub log: ChatLog,
    pub docs: AnswerDocs,
    pub ended: bool,
}

impl Transcript {
    /// Takes a whole log in place of the one held; an open tool output stays
    /// open when its row survives.
    pub(crate) fn replace(&mut self, entries: Vec<ChatEntry>, hidden: u32) {
        self.log.reset(entries, hidden);
        self.docs.refresh(&self.log, &IssueContext::default());
    }

    /// Folds in `entries` as a chat log upserts them, and marks the run ended
    /// when `ended`.
    pub(crate) fn append(&mut self, entries: Vec<ChatEntry>, ended: bool) {
        self.log.upsert(entries);
        self.docs.refresh(&self.log, &IssueContext::default());
        self.ended |= ended;
    }

    /// The transcript's rows and their answers' documents, as the chat's row
    /// functions draw them.
    pub(crate) fn rows(&self) -> ChatRows<'_> {
        ChatRows {
            log: &self.log,
            docs: &self.docs,
        }
    }

    /// Expands the output of tool call `id`, or collapses it again.
    pub(crate) fn toggle(&mut self, id: &str) {
        self.log.toggle_expanded(id);
    }
}

/// How a follow pane draws its transcript: as the chat draws a session's
/// rows, which a pane opens in until switched, or as a log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TranscriptView {
    /// The chat pane's rows, read-only.
    #[default]
    Chat,
    /// The log: a line per call, its output under it.
    Log,
}

impl TranscriptView {
    /// The header switch's segment label.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Log => "Log",
        }
    }

    /// The header switch's segment tooltip.
    pub(crate) fn tip(self) -> &'static str {
        match self {
            Self::Chat => "Show the transcript as chat rows",
            Self::Log => "Show the transcript as a log",
        }
    }
}

/// The output lines a collapsed tool call draws before its count.
const COLLAPSED_LINES: usize = 5;

/// The key the hidden-entries note is drawn under, in place of an entry id.
pub(crate) const HIDDEN_NOTE_KEY: &str = "note:hidden";

/// Where a tool call stands, which colours its dot and its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallStatus {
    /// No result yet.
    Running,
    /// A result that is not an error.
    Done,
    /// A result that is an error.
    Failed,
}

/// What a tool call draws under its output lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogMore {
    /// Nothing: every line is shown and none were cut.
    None,
    /// `+{n} lines`: `n` output lines are not shown.
    Collapsed(usize),
    /// `show less`: an expanded output past the collapsed length.
    Expanded,
}

/// A tool call as the log draws it: its name, the short directory a
/// leading `cd` changed into, the rest of its summary, and the output lines
/// shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogCall<'a> {
    pub id: &'a str,
    pub status: CallStatus,
    pub name: &'a str,
    pub cwd: Option<String>,
    pub rest: String,
    pub output: Vec<&'a str>,
    pub more: LogMore,
}

/// One entry of a transcript's log, in drawing order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LogRow<'a> {
    /// A muted line: the hidden-entries note or a system row, keyed by
    /// [`HIDDEN_NOTE_KEY`] or the row's id.
    Note { key: String, text: String },
    /// An answer, drawn from its parsed document.
    Answer { id: &'a str, text: &'a str },
    /// A tool call and its output.
    Call(LogCall<'a>),
}

/// The rows `transcript`'s log draws: the hidden-entries note first when
/// entries were dropped, then each answer, system row and tool call in
/// order; other entries draw nothing.
pub(crate) fn log_rows(transcript: &Transcript) -> Vec<LogRow<'_>> {
    let mut rows = Vec::new();
    let hidden = transcript.log.hidden();
    if hidden > 0 {
        rows.push(LogRow::Note {
            key: HIDDEN_NOTE_KEY.to_owned(),
            text: format!("… {hidden} earlier entries not shown"),
        });
    }
    rows.extend(
        transcript
            .log
            .entries()
            .filter_map(|entry| log_row(transcript, entry)),
    );
    rows
}

/// The row `entry` draws, if any.
fn log_row<'a>(transcript: &'a Transcript, entry: &'a ChatEntry) -> Option<LogRow<'a>> {
    match entry {
        ChatEntry::Answer { id, text, .. } => Some(LogRow::Answer { id, text }),
        ChatEntry::System { id, text } => Some(LogRow::Note {
            key: id.clone(),
            text: text.clone(),
        }),
        ChatEntry::Tool {
            id,
            name,
            summary,
            result,
            ..
        } => Some(LogRow::Call(log_call(
            (id, name, summary),
            result.as_ref(),
            transcript.log.is_expanded(id),
        ))),
        _ => None,
    }
}

/// Tool call `id` of tool `name` with `summary` and `result`, its output
/// shown whole when `expanded`; a shell tool's leading `cd` folds into a
/// short directory.
fn log_call<'a>(
    (id, name, summary): (&'a str, &'a str, &'a str),
    result: Option<&'a ToolOutcome>,
    expanded: bool,
) -> LogCall<'a> {
    let folded = ShellFamily::of_tool(name).and_then(|_| shell_lines::leading_cd(summary));
    let (cwd, rest) = match folded {
        Some((dir, rest)) => (Some(shell_lines::short_cwd(dir)), rest.to_owned()),
        None => (None, summary.to_owned()),
    };
    let status = match result {
        None => CallStatus::Running,
        Some(outcome) if outcome.is_error => CallStatus::Failed,
        Some(_) => CallStatus::Done,
    };
    let lines = result.map_or_else(Vec::new, |outcome| outcome.text.lines().collect());
    let (output, more) = cut_output(lines, expanded);
    LogCall {
        id,
        status,
        name,
        cwd,
        rest,
        output,
        more,
    }
}

/// `lines` as a call shows them: all of them when `expanded` or no more
/// than [`COLLAPSED_LINES`], else the first ones and the count of the rest.
fn cut_output(mut lines: Vec<&str>, expanded: bool) -> (Vec<&str>, LogMore) {
    let total = lines.len();
    if total <= COLLAPSED_LINES {
        return (lines, LogMore::None);
    }
    if expanded {
        return (lines, LogMore::Expanded);
    }
    lines.truncate(COLLAPSED_LINES);
    (lines, LogMore::Collapsed(total - COLLAPSED_LINES))
}

/// A call's line: `{name} {cwd} › {rest}` with a directory, `{name} {rest}`
/// without, and the name alone with no summary.
pub(crate) fn call_text(call: &LogCall<'_>) -> String {
    match (&call.cwd, call.rest.is_empty()) {
        (Some(cwd), _) => format!("{} {cwd} › {}", call.name, call.rest),
        (None, true) => call.name.to_owned(),
        (None, false) => format!("{} {}", call.name, call.rest),
    }
}

/// The bytes of a call's line ([`call_text`]) its folded directory and the
/// ` › ` after it take, when it folded one.
pub(crate) fn call_cwd_range(call: &LogCall<'_>) -> Option<std::ops::Range<usize>> {
    let cwd = call.cwd.as_ref()?;
    let start = call.name.len() + 1;
    Some(start..start + cwd.len() + " › ".len())
}

/// The line under a call's output: `+{n} lines` or `show less`.
pub(crate) fn more_text(more: LogMore) -> Option<String> {
    match more {
        LogMore::None => None,
        LogMore::Collapsed(hidden) => Some(format!("+{hidden} lines")),
        LogMore::Expanded => Some("show less".to_owned()),
    }
}

/// The text of each line `transcript`'s log draws, in order: a note's text,
/// an answer's lines, a call's line then `Running…` or its output lines and
/// the line under them.
pub(crate) fn log_lines(transcript: &Transcript) -> Vec<String> {
    let mut lines = Vec::new();
    for row in log_rows(transcript) {
        match row {
            LogRow::Note { text, .. } => lines.push(text),
            LogRow::Answer { text, .. } => lines.extend(text.lines().map(str::to_owned)),
            LogRow::Call(call) => {
                lines.push(call_text(&call));
                if call.status == CallStatus::Running {
                    lines.push("Running…".to_owned());
                }
                lines.extend(call.output.iter().map(|line| (*line).to_owned()));
                lines.extend(more_text(call.more));
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::DISPLAY_CAP;
    use protocol::{ToolKind, ToolOutcome};

    fn answer(id: &str, text: &str) -> ChatEntry {
        ChatEntry::Answer {
            id: id.to_owned(),
            text: text.to_owned(),
            live: false,
        }
    }

    fn tool(id: &str, summary: &str, result: Option<(&str, bool)>) -> ChatEntry {
        ChatEntry::Tool {
            id: id.to_owned(),
            name: "Bash".to_owned(),
            summary: summary.to_owned(),
            input: String::new(),
            result: result.map(|(text, is_error)| ToolOutcome {
                text: text.to_owned(),
                is_error,
            }),
            parent_id: None,
            tail_paths: Vec::new(),
            kind: ToolKind::Run,
            script: None,
        }
    }

    fn held(entries: Vec<ChatEntry>) -> Transcript {
        let mut transcript = Transcript::default();
        transcript.replace(entries, 0);
        transcript
    }

    fn entries(transcript: &Transcript) -> Vec<ChatEntry> {
        transcript.log.entries().cloned().collect::<Vec<_>>()
    }

    const SEVEN: &str = "l1\nl2\nl3\nl4\nl5\nl6\nl7";

    #[test]
    fn replace_sets_entries_and_hidden_and_keeps_a_surviving_open_output() {
        let mut transcript = held(vec![
            tool("t1", "ls", Some(("out", false))),
            answer("a1", "old"),
        ]);
        transcript.toggle("t1");

        let kept = vec![tool("t1", "ls", Some(("out", false))), answer("a2", "new")];
        transcript.replace(kept.clone(), 7);

        assert_eq!(entries(&transcript), kept);
        assert_eq!(transcript.log.hidden(), 7);
        assert!(
            transcript.log.is_expanded("t1"),
            "a surviving open output stays open"
        );

        transcript.replace(vec![answer("a3", "x")], 0);

        assert!(!transcript.log.is_expanded("t1"), "a row that left closes");
    }

    #[test]
    fn append_replaces_a_known_id_in_place_and_adds_new_ones() {
        let mut transcript = held(vec![tool("t1", "ls", None), answer("a1", "hi")]);

        transcript.append(
            vec![tool("t1", "ls", Some(("out", false))), answer("a2", "bye")],
            false,
        );

        assert_eq!(
            entries(&transcript),
            vec![
                tool("t1", "ls", Some(("out", false))),
                answer("a1", "hi"),
                answer("a2", "bye"),
            ]
        );
        assert!(!transcript.ended);
    }

    /// A transcript that held four hidden entries and took three past the cap.
    fn capped() -> Transcript {
        let mut transcript = Transcript::default();
        transcript.replace(Vec::new(), 4);
        let entries = (0..DISPLAY_CAP + 3)
            .map(|at| answer(&format!("a{at}"), "hi"))
            .collect();
        transcript.append(entries, false);
        transcript
    }

    #[test]
    fn append_drops_the_oldest_past_the_cap_and_counts_them_hidden() {
        let transcript = capped();

        assert_eq!(transcript.log.len(), DISPLAY_CAP);
        assert_eq!(transcript.log.entries().next(), Some(&answer("a3", "hi")));
        assert_eq!(
            transcript.log.hidden(),
            7,
            "the three dropped add to the four"
        );
    }

    #[test]
    fn append_skips_an_update_to_an_entry_trimmed_off_the_top() {
        let mut transcript = capped();

        transcript.append(vec![answer("a0", "late")], false);

        assert_eq!(transcript.log.len(), DISPLAY_CAP);
        assert!(
            transcript.log.get("a0").is_none(),
            "a trimmed id is not added again"
        );
    }

    #[test]
    fn an_answer_has_a_parsed_doc_after_replace_and_append() {
        let mut transcript = held(vec![answer("a1", "**hi**")]);
        assert!(transcript.docs.get("a1").is_some());

        transcript.append(vec![answer("a2", "x")], false);

        assert!(transcript.docs.get("a2").is_some());
    }

    #[test]
    fn append_marks_ended() {
        let mut transcript = held(Vec::new());
        transcript.append(Vec::new(), true);
        assert!(transcript.ended);
        transcript.append(Vec::new(), false);
        assert!(transcript.ended, "an ended run stays ended");
    }

    /// The first call `transcript` draws, if any.
    fn first_call(transcript: &Transcript) -> Option<LogCall<'_>> {
        log_rows(transcript).into_iter().find_map(|row| match row {
            LogRow::Call(call) => Some(call),
            _ => None,
        })
    }

    #[test]
    fn an_answer_draws_its_lines() {
        let transcript = held(vec![answer("a1", "first\nsecond")]);
        assert_eq!(
            log_rows(&transcript),
            [LogRow::Answer {
                id: "a1",
                text: "first\nsecond"
            }]
        );
        assert_eq!(log_lines(&transcript), ["first", "second"]);
    }

    #[test]
    fn log_rows_cut_output_to_five_and_count_the_rest() {
        let transcript = held(vec![tool("t1", "ls", Some((SEVEN, false)))]);
        assert_eq!(
            first_call(&transcript).map(|call| (call.status, call.output, call.more)),
            Some((
                CallStatus::Done,
                vec!["l1", "l2", "l3", "l4", "l5"],
                LogMore::Collapsed(2)
            ))
        );
        assert_eq!(
            log_lines(&transcript),
            ["Bash ls", "l1", "l2", "l3", "l4", "l5", "+2 lines"]
        );
        let five = held(vec![tool("t1", "ls", Some(("a\nb\nc\nd\ne", false)))]);
        assert_eq!(
            first_call(&five).map(|call| (call.output.len(), call.more)),
            Some((5, LogMore::None)),
            "five lines draw whole"
        );
        let empty = held(vec![tool("t1", "ls", Some(("", false)))]);
        assert_eq!(
            first_call(&empty).map(|call| (call.output, call.more)),
            Some((Vec::new(), LogMore::None)),
            "an empty result draws no line"
        );
    }

    #[test]
    fn an_expanded_call_says_show_less() {
        let mut transcript = held(vec![tool("t1", "ls", Some((SEVEN, false)))]);
        transcript.toggle("t1");
        assert_eq!(
            log_lines(&transcript),
            [
                "Bash ls",
                "l1",
                "l2",
                "l3",
                "l4",
                "l5",
                "l6",
                "l7",
                "show less"
            ]
        );
        transcript.toggle("t1");
        assert_eq!(
            first_call(&transcript).map(|call| call.more),
            Some(LogMore::Collapsed(2)),
            "a second toggle collapses it"
        );
    }

    #[test]
    fn a_running_call_has_no_output() {
        let transcript = held(vec![tool("t1", "cargo test", None)]);
        assert_eq!(
            first_call(&transcript).map(|call| (call.status, call.output.len(), call.more)),
            Some((CallStatus::Running, 0, LogMore::None))
        );
        assert_eq!(log_lines(&transcript), ["Bash cargo test", "Running…"]);
    }

    #[test]
    fn a_failed_call_draws_its_output_as_failed() {
        let transcript = held(vec![tool("t1", "ls", Some(("no\nsuch", true)))]);
        assert_eq!(
            first_call(&transcript).map(|call| call.status),
            Some(CallStatus::Failed)
        );
        assert_eq!(log_lines(&transcript), ["Bash ls", "no", "such"]);
    }

    #[test]
    fn a_shell_calls_leading_cd_folds_into_a_short_cwd() {
        let summary = "cd X:/dev/yaat.wt/yaat-3283/yaat && uv run x.py";
        let transcript = held(vec![tool("t1", summary, None)]);
        assert_eq!(
            first_call(&transcript).map(|call| (call.cwd, call.rest)),
            Some((Some("yaat-3283/yaat".to_owned()), "uv run x.py".to_owned()))
        );
        assert_eq!(
            log_lines(&transcript).first().map(String::as_str),
            Some("Bash yaat-3283/yaat › uv run x.py")
        );
    }

    #[test]
    fn call_text_without_a_summary_is_the_name() {
        let transcript = held(vec![tool("t1", "", None)]);
        assert_eq!(
            first_call(&transcript).map(|call| call_text(&call)),
            Some("Bash".to_owned())
        );
    }

    #[test]
    fn thinking_and_turn_end_draw_nothing() {
        let transcript = held(vec![
            ChatEntry::Thinking {
                id: "k1".to_owned(),
                secs: Some(3),
            },
            ChatEntry::TurnEnd {
                id: "e1".to_owned(),
                duration_ms: Some(10),
            },
            ChatEntry::System {
                id: "s1".to_owned(),
                text: "cleared".to_owned(),
            },
        ]);
        assert_eq!(
            log_rows(&transcript),
            [LogRow::Note {
                key: "s1".to_owned(),
                text: "cleared".to_owned()
            }],
            "only the system row draws"
        );
    }

    #[test]
    fn hidden_entries_draw_a_first_note() {
        let mut transcript = Transcript::default();
        transcript.replace(vec![answer("a1", "hi")], 12);
        assert_eq!(
            log_rows(&transcript).first(),
            Some(&LogRow::Note {
                key: HIDDEN_NOTE_KEY.to_owned(),
                text: "… 12 earlier entries not shown".to_owned()
            })
        );
        assert_eq!(
            log_lines(&transcript),
            ["… 12 earlier entries not shown", "hi"]
        );
    }

    #[test]
    fn transcript_key_round_trips_each_source() {
        let run = TranscriptSource::DispatchRun {
            run_id: "r1".to_owned(),
        };
        let sub = TranscriptSource::Subagent {
            session_id: "s1".to_owned(),
            agent_id: "a1".to_owned(),
        };
        assert_eq!(
            TranscriptKey::from_source(&run),
            Some(TranscriptKey::Run("r1".to_owned()))
        );
        assert_eq!(
            TranscriptKey::from_source(&sub),
            Some(TranscriptKey::Subagent {
                session_id: "s1".to_owned(),
                agent_id: "a1".to_owned(),
            })
        );
        for source in [run, sub] {
            let key = TranscriptKey::from_source(&source);
            assert_eq!(key.map(|key| key.to_source()), Some(source));
        }
    }

    #[test]
    fn a_run_subagent_key_round_trips_its_source() {
        let source = TranscriptSource::RunSubagent {
            run_id: "d1".to_owned(),
            agent_id: "r1a".to_owned(),
        };
        let key = TranscriptKey::from_source(&source);
        assert_eq!(
            key,
            Some(TranscriptKey::RunSubagent {
                run_id: "d1".to_owned(),
                agent_id: "r1a".to_owned(),
            })
        );
        assert_eq!(key.map(|key| key.to_source()), Some(source));
    }

    #[test]
    fn an_unknown_source_has_no_key() {
        assert_eq!(TranscriptKey::from_source(&TranscriptSource::Unknown), None);
    }
}
