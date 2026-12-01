//! A followed dispatch run's or subagent's transcript, drawn the way the
//! agent draws a session in a terminal: each answer and tool call under a
//! `●`, a tool's output under it after `⎿`, cut to its first lines until
//! clicked. The model is plain Rust, so every rule is unit-tested;
//! `RootView` keeps one per followed run or subagent and draws its lines.

use protocol::{ChatEntry, TranscriptSource};

use crate::answer_docs::AnswerDocs;
use crate::chat::ChatLog;
use crate::chat_view::ChatRows;
use crate::links::IssueContext;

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
    #[expect(dead_code, reason = "a transcript pane's rows read it")]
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

/// The output lines a collapsed tool call draws before its count.
const COLLAPSED_LINES: usize = 5;

/// How a transcript line is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineKind {
    Answer,
    Tool,
    Output,
    Error,
    Muted,
}

/// The key the hidden-entries note line is drawn under, in place of an
/// entry id.
pub(crate) const HIDDEN_NOTE_KEY: &str = "note:hidden";

/// One drawn line of a transcript; `entry` names the tool call a click on
/// it expands or collapses, and `drawn_by` the entry that drew it (the
/// hidden-entries note's [`HIDDEN_NOTE_KEY`]), which a selection keys on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranscriptLine {
    pub text: String,
    pub kind: LineKind,
    pub entry: Option<String>,
    pub drawn_by: String,
}

/// The lines `transcript` draws, in entry order.
pub(crate) fn transcript_lines(transcript: &Transcript) -> Vec<TranscriptLine> {
    let mut lines = Vec::new();
    if transcript.log.hidden() > 0 {
        let note = format!("… {} earlier entries not shown", transcript.log.hidden());
        lines.push(plain(note, LineKind::Muted, HIDDEN_NOTE_KEY));
    }
    for entry in transcript.log.entries() {
        match entry {
            ChatEntry::Answer { id, text, .. } => answer_lines(id, text, &mut lines),
            ChatEntry::Tool {
                id,
                name,
                summary,
                result,
                ..
            } => {
                let call = ToolCall {
                    id,
                    name,
                    summary,
                    result: result.as_ref(),
                    expanded: transcript.log.is_expanded(id),
                };
                tool_lines(&call, &mut lines);
            }
            ChatEntry::System { id, text } => {
                lines.push(plain(text.clone(), LineKind::Muted, id));
            }
            _ => {}
        }
    }
    lines
}

/// A line no click acts on, drawn by `drawn_by`.
fn plain(text: String, kind: LineKind, drawn_by: &str) -> TranscriptLine {
    TranscriptLine {
        text,
        kind,
        entry: None,
        drawn_by: drawn_by.to_owned(),
    }
}

/// Answer `id`'s lines: the first after `●`, the rest indented under it.
fn answer_lines(id: &str, text: &str, lines: &mut Vec<TranscriptLine>) {
    let mut rows = text.lines();
    let first = rows.next().unwrap_or_default();
    lines.push(plain(format!("● {first}"), LineKind::Answer, id));
    lines.extend(rows.map(|row| plain(format!("  {row}"), LineKind::Answer, id)));
}

/// A tool call as its lines draw it.
struct ToolCall<'a> {
    id: &'a str,
    name: &'a str,
    summary: &'a str,
    result: Option<&'a protocol::ToolOutcome>,
    expanded: bool,
}

/// A tool call's lines: the call, then its output under `⎿`, or `Running…`
/// while it has none; each carries the call's id.
fn tool_lines(call: &ToolCall<'_>, lines: &mut Vec<TranscriptLine>) {
    let line = |text: String, kind: LineKind| TranscriptLine {
        text,
        kind,
        entry: Some(call.id.to_owned()),
        drawn_by: call.id.to_owned(),
    };
    let head = if call.summary.is_empty() {
        format!("● {}", call.name)
    } else {
        format!("● {}({})", call.name, call.summary)
    };
    lines.push(line(head, LineKind::Tool));
    let Some(result) = call.result else {
        lines.push(line("  ⎿  Running…".to_owned(), LineKind::Muted));
        return;
    };
    let kind = if result.is_error {
        LineKind::Error
    } else {
        LineKind::Output
    };
    let rows: Vec<&str> = result.text.lines().collect();
    let shown = if call.expanded {
        rows.len()
    } else {
        rows.len().min(COLLAPSED_LINES)
    };
    for (at, row) in rows.iter().take(shown).enumerate() {
        let lead = if at == 0 { "  ⎿  " } else { "     " };
        lines.push(line(format!("{lead}{row}"), kind));
    }
    if shown < rows.len() {
        let more = format!("     … +{} lines", rows.len() - shown);
        lines.push(line(more, LineKind::Muted));
    }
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

    fn texts(transcript: &Transcript) -> Vec<String> {
        transcript_lines(transcript)
            .into_iter()
            .map(|line| line.text)
            .collect()
    }

    fn line(text: &str, kind: LineKind, entry: Option<&str>, drawn_by: &str) -> TranscriptLine {
        TranscriptLine {
            text: text.to_owned(),
            kind,
            entry: entry.map(str::to_owned),
            drawn_by: drawn_by.to_owned(),
        }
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

    #[test]
    fn an_answer_draws_with_a_bullet_and_indents_its_further_lines() {
        let transcript = held(vec![answer("a1", "first\nsecond")]);
        assert_eq!(
            transcript_lines(&transcript),
            vec![
                line("● first", LineKind::Answer, None, "a1"),
                line("  second", LineKind::Answer, None, "a1"),
            ]
        );
    }

    #[test]
    fn a_running_tool_shows_running() {
        let transcript = held(vec![tool("t1", "cargo test", None)]);
        assert_eq!(
            transcript_lines(&transcript),
            vec![
                line("● Bash(cargo test)", LineKind::Tool, Some("t1"), "t1"),
                line("  ⎿  Running…", LineKind::Muted, Some("t1"), "t1"),
            ]
        );
    }

    #[test]
    fn a_tool_shows_five_output_lines_then_a_count() {
        let transcript = held(vec![tool("t1", "ls", Some((SEVEN, false)))]);
        assert_eq!(
            transcript_lines(&transcript),
            vec![
                line("● Bash(ls)", LineKind::Tool, Some("t1"), "t1"),
                line("  ⎿  l1", LineKind::Output, Some("t1"), "t1"),
                line("     l2", LineKind::Output, Some("t1"), "t1"),
                line("     l3", LineKind::Output, Some("t1"), "t1"),
                line("     l4", LineKind::Output, Some("t1"), "t1"),
                line("     l5", LineKind::Output, Some("t1"), "t1"),
                line("     … +2 lines", LineKind::Muted, Some("t1"), "t1"),
            ]
        );
    }

    #[test]
    fn an_expanded_tool_shows_all_its_output() {
        let mut transcript = held(vec![tool("t1", "ls", Some((SEVEN, false)))]);
        transcript.toggle("t1");
        assert_eq!(
            texts(&transcript),
            [
                "● Bash(ls)",
                "  ⎿  l1",
                "     l2",
                "     l3",
                "     l4",
                "     l5",
                "     l6",
                "     l7"
            ]
        );
        transcript.toggle("t1");
        assert_eq!(texts(&transcript).len(), 7, "a second toggle collapses it");
    }

    #[test]
    fn a_failed_tool_draws_its_output_as_error() {
        let transcript = held(vec![tool("t1", "ls", Some(("no\nsuch", true)))]);
        assert_eq!(
            transcript_lines(&transcript),
            vec![
                line("● Bash(ls)", LineKind::Tool, Some("t1"), "t1"),
                line("  ⎿  no", LineKind::Error, Some("t1"), "t1"),
                line("     such", LineKind::Error, Some("t1"), "t1"),
            ]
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
            transcript_lines(&transcript),
            vec![line("cleared", LineKind::Muted, None, "s1")],
            "only the system row draws"
        );
    }

    #[test]
    fn hidden_entries_draw_a_first_note() {
        let mut transcript = Transcript::default();
        transcript.replace(vec![answer("a1", "hi")], 12);
        assert_eq!(
            transcript_lines(&transcript),
            vec![
                line(
                    "… 12 earlier entries not shown",
                    LineKind::Muted,
                    None,
                    HIDDEN_NOTE_KEY
                ),
                line("● hi", LineKind::Answer, None, "a1"),
            ]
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

    #[test]
    fn an_empty_summary_draws_just_the_tool_name() {
        let transcript = held(vec![tool("t1", "", None)]);
        assert_eq!(
            texts(&transcript).first().map(String::as_str),
            Some("● Bash")
        );
    }
}
