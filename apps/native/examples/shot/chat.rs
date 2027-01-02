//! The chat shots: scripted replies, screens, permissions, questions and the model picker.

use chrono::{DateTime, Utc};
use protocol::{
    ChatEntry, ChatOption, ChatPrompt, ChatPromptKind, ChatQuestionTab, ChatScreen, ComposerState,
    DaemonMessage, ScriptFacts, StretchLine, SummarySource, ToolKind, ToolOutcome, WorkShell,
    WorkSubagent,
};
use serde_json::json;

use crate::consts::{BTW_PROMPT, DIFF_PATH, MODEL_PICKER_PROMPT, SUMMARY_OPEN_LINE};
use crate::rows::Row;
use crate::texts::{FOOTER_LOG, FOOTER_SPECS};

/// One finished or running tool call of the `chat` shot.
pub(super) fn chat_tool(
    id: &str,
    name: &str,
    kind: ToolKind,
    summary: &str,
    result: Option<&str>,
) -> ChatEntry {
    ChatEntry::Tool {
        id: id.to_owned(),
        name: name.to_owned(),
        summary: summary.to_owned(),
        input: format!("{{\"file_path\": \"{DIFF_PATH}\"}}"),
        result: result.map(|text| ToolOutcome {
            text: text.to_owned(),
            is_error: false,
        }),
        parent_id: None,
        tail_paths: Vec::new(),
        kind,
        script: None,
    }
}

/// Script call `id` of the `chat` shot carrying `facts`, its result failed
/// or not.
fn chat_script(id: &str, facts: ScriptFacts, failed: bool) -> ChatEntry {
    ChatEntry::Tool {
        id: id.to_owned(),
        name: "REPL".to_owned(),
        summary: facts.description.clone(),
        input: "{\"code\": \"await read(footer)\"}".to_owned(),
        result: Some(ToolOutcome {
            text: if failed { "error" } else { "ok" }.to_owned(),
            is_error: failed,
        }),
        parent_id: None,
        tail_paths: Vec::new(),
        kind: ToolKind::Script,
        script: Some(facts),
    }
}

/// Call `entry` as one the script `parent` ran.
fn ran_by(mut entry: ChatEntry, parent: &str) -> ChatEntry {
    if let ChatEntry::Tool { parent_id, .. } = &mut entry {
        *parent_id = Some(parent.to_owned());
    }
    entry
}

/// The `chat` shot's two Code Mode scripts: a done one that read two files
/// and ran a command, and a failed one with its error.
fn chat_scripts() -> Vec<ChatEntry> {
    let done = ScriptFacts {
        description: "Read the footer and its spec".to_owned(),
        eval: Some(12),
        ms: Some(3200),
        error: None,
    };
    let failed = ScriptFacts {
        description: "Sum the pill widths".to_owned(),
        eval: Some(13),
        ms: Some(900),
        error: Some("TypeError: undefined is not an object".to_owned()),
    };
    vec![
        chat_script("x1", done, false),
        ran_by(
            chat_tool("x1r1", "Read", ToolKind::Read, DIFF_PATH, Some("412 lines")),
            "x1",
        ),
        ran_by(
            chat_tool(
                "x1r2",
                "Read",
                ToolKind::Read,
                "footer_spec.rs",
                Some("88 lines"),
            ),
            "x1",
        ),
        ran_by(
            chat_tool(
                "x1b1",
                "Bash",
                ToolKind::Run,
                "git diff --stat",
                Some("1 file"),
            ),
            "x1",
        ),
        chat_script("x2", failed, true),
    ]
}

/// The `chat` shot's read, search and run calls, a thinking row between two
/// of them, which follow `chat_scripts` and Compact draws with them as one
/// line.
fn footer_run() -> Vec<ChatEntry> {
    vec![
        chat_tool(
            "t4",
            "Read",
            ToolKind::Read,
            "apps/native/tests/ui/ui_footer.rs",
            Some("214 lines"),
        ),
        ChatEntry::Thinking {
            id: "k2".to_owned(),
            secs: Some(4),
        },
        chat_tool(
            "t5",
            "Grep",
            ToolKind::Search,
            "fn pill_gap",
            Some("3 matches"),
        ),
        chat_tool(
            "t6",
            "Glob",
            ToolKind::Search,
            "**/footer*.rs",
            Some("2 files"),
        ),
        chat_tool(
            "t7",
            "Bash",
            ToolKind::Run,
            "git status --short",
            Some("M footer.rs"),
        ),
    ]
}

/// The `phone-session` shot's done Code Mode script, which ran two reads.
fn phone_script() -> ChatEntry {
    let facts = ScriptFacts {
        description: "Check the pill gap in the footer spec".to_owned(),
        eval: Some(7),
        ms: Some(1800),
        error: None,
    };
    chat_script("x1", facts, false)
}

/// The `phone-session` shot's conversation: a message, three read calls (too
/// few to fold on the phone), an answer with a little Markdown, a Bash call
/// and a done script that ran two reads (drawn as its one line), the agent
/// working on.
pub(super) fn phone_chat_reply(session_id: &str, request_id: Option<String>) -> DaemonMessage {
    let tool = chat_tool;
    let answer = "The install step now **checks the hash** before it unpacks:\n\n\
                  - `verify()` reads the `.sha256` beside the download\n\
                  - a mismatch stops with the expected value";
    let entries = vec![
        ChatEntry::User {
            id: "u1".to_owned(),
            text: "Make the installer check its download before unpacking.".to_owned(),
            pending: false,
        },
        tool(
            "t1",
            "Read",
            ToolKind::Read,
            "apps/native/src/phone/install.rs",
            Some("188 lines"),
        ),
        tool(
            "t2",
            "Read",
            ToolKind::Read,
            "apps/native/src/phone/hash.rs",
            Some("41 lines"),
        ),
        tool(
            "t3",
            "Read",
            ToolKind::Read,
            "apps/native/README.md",
            Some("96 lines"),
        ),
        ChatEntry::Answer {
            id: "a1".to_owned(),
            text: answer.to_owned(),
            live: false,
        },
        tool(
            "t4",
            "Bash",
            ToolKind::Run,
            "cargo nextest run -p rustling-tulip-native",
            Some("Tests  42 passed (42)"),
        ),
        phone_script(),
        ran_by(
            tool(
                "x1r1",
                "Read",
                ToolKind::Read,
                "apps/native/src/footer.rs",
                Some("212 lines"),
            ),
            "x1",
        ),
        ran_by(
            tool(
                "x1r2",
                "Read",
                ToolKind::Read,
                "apps/native/tests/ui/ui_footer.rs",
                Some("214 lines"),
            ),
            "x1",
        ),
    ];
    DaemonMessage::Chat {
        session_id: session_id.to_owned(),
        entries,
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Working,
            prompt: None,
        },
        request_id,
        catching_up: false,
    }
}

/// The `chat` shot's conversation: a row of each kind, a tool card done and
/// one still running, a run of two Code Mode scripts (one done, one failed)
/// and read, search and run calls with a thinking row between two (one
/// Compact line, the scripts' lines under it), a message not yet in the
/// transcript, and a live answer, under `screen`.
pub(super) fn chat_reply(
    session_id: &str,
    request_id: Option<String>,
    screen: ChatScreen,
) -> DaemonMessage {
    let tool = chat_tool;
    let answer = "The footer now keeps **8 px** between its \
                  {{pills|pills, the {{status chips|status, branch and model chips}} along \
                  its bottom edge}}, so it {{reads calmer|reads calmer at a glance}}:\n\n\
                  - `pill()` takes the gap from its caller\n\
                  - the colours come from `palette.rs`\n\n\
                  ```rust\nlet gap = px(8.0);\n```";
    let mut entries = vec![
        ChatEntry::System {
            id: "cleared:c1".to_owned(),
            text: "Conversation cleared".to_owned(),
        },
        ChatEntry::User {
            id: "u1".to_owned(),
            text: "Tighten the footer spacing and check the pill colours.".to_owned(),
            pending: false,
        },
        ChatEntry::Thinking {
            id: "k1".to_owned(),
            secs: Some(14),
        },
        tool("t1", "Read", ToolKind::Read, DIFF_PATH, Some("412 lines")),
        ChatEntry::Receipt {
            id: "r1".to_owned(),
            question: "Allow Edit on footer.rs?".to_owned(),
            answer: "Yes".to_owned(),
        },
        tool(
            "t2",
            "Edit",
            ToolKind::Other,
            "footer.rs: the pill gap 6 px to 8 px",
            Some("ok"),
        ),
        ChatEntry::Answer {
            id: "a1".to_owned(),
            text: answer.to_owned(),
            live: false,
        },
        ChatEntry::TurnEnd {
            id: "e1".to_owned(),
            duration_ms: Some(72_000),
        },
        ChatEntry::User {
            id: "u2".to_owned(),
            text: "Now run the footer specs.".to_owned(),
            pending: true,
        },
        ChatEntry::Tool {
            id: "t3".to_owned(),
            name: "Bash".to_owned(),
            summary: FOOTER_SPECS.to_owned(),
            input: format!("{:#}", serde_json::json!({ "command": FOOTER_SPECS })),
            result: None,
            parent_id: None,
            tail_paths: vec![FOOTER_LOG.to_owned()],
            kind: ToolKind::Run,
            script: None,
        },
    ];
    entries.extend(chat_scripts());
    entries.extend(footer_run());
    entries.push(ChatEntry::Answer {
        id: "live:m2".to_owned(),
        text: "Running the footer specs now.\nThe first two pass".to_owned(),
        live: true,
    });
    DaemonMessage::Chat {
        session_id: session_id.to_owned(),
        entries,
        hidden: 0,
        screen,
        request_id,
        catching_up: false,
    }
}

/// The `summary` shot's screen: a Permission dialog for the footer specs'
/// command, pinned over the lines.
pub(super) fn permission_screen() -> ChatScreen {
    let options = [(1, "Yes"), (2, "Yes, and don't ask again"), (3, "No")]
        .into_iter()
        .map(|(number, label)| ChatOption {
            number,
            label: label.to_owned(),
            description: None,
            selected: false,
        })
        .collect();
    ChatScreen {
        composer: ComposerState::Dialog,
        prompt: Some(ChatPrompt {
            id: "perm-1".to_owned(),
            kind: ChatPromptKind::Permission,
            subject: "cargo nextest run footer".to_owned(),
            body: "Do you want to run this command?".to_owned(),
            options,
            questions: Vec::new(),
            can_amend: true,
            always_allow_tip: None,
            multi: false,
            cursor: Some(1),
            adjust: None,
            preview: None,
        }),
    }
}

/// The `chat` shot's screen: the second of two questions, its first
/// answered, its question wrapped, two of its options described, and its
/// "Type something" option with the card's empty box beside it.
pub(super) fn question_screen() -> ChatScreen {
    let options = [
        (
            1,
            "Integer helpers",
            Some("add, sub and div: the bodies that changed most since the last release"),
        ),
        (
            2,
            "Float helpers",
            Some("Moved files only; their bodies are as they were"),
        ),
        (3, "Both", None),
        (4, "Type something", None),
    ]
    .into_iter()
    .map(|(number, label, description)| ChatOption {
        number,
        label: label.to_owned(),
        description: description.map(str::to_owned),
        selected: false,
    })
    .collect();
    let questions = [("Scope", true, false), ("Tests", false, true)]
        .into_iter()
        .map(|(label, answered, current)| ChatQuestionTab {
            label: label.to_owned(),
            answered,
            current,
        })
        .collect();
    ChatScreen {
        composer: ComposerState::Dialog,
        prompt: Some(ChatPrompt {
            id: "ask-1".to_owned(),
            kind: ChatPromptKind::Question,
            subject: "Which helpers should the new footer specs cover first, given that the release goes out \
                to the beta channel tomorrow morning?"
                .to_owned(),
            body: String::new(),
            options,
            questions,
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: Some(1),
            adjust: None,
            preview: None,
        }),
    }
}

/// The `chat-waiting` shot's asking session: `s-petal` waits on the two
/// questions its hooks reported.
pub(super) fn waiting_rows(rows: &mut [Row]) {
    for row in rows.iter_mut().filter(|row| row.id == "s-petal") {
        row.status = "awaiting_input";
        row.extra["pending_input"] = json!({
            "kind": "question",
            "questions": [
                {
                    "question": "Which helpers should the new footer specs cover first?",
                    "header": "Scope",
                    "options": ["Integer helpers", "Float helpers", "Both"],
                    "option_descriptions": [
                        "add, sub and div: the bodies that changed most since the last release",
                        "Moved files only; their bodies are as they were",
                        "",
                    ],
                    "multi_select": false,
                },
                {
                    "question": "Which checks gate the change?",
                    "header": "Tests",
                    "options": ["fmt and clippy", "The full suite"],
                    "multi_select": true,
                },
            ],
        });
    }
}

/// The `chat-btw` shot's screen: an answered `/btw` side question as the
/// daemon reads the 2.1.330 screen, its question and answer as the card's
/// body and Close its one option.
pub(super) fn btw_screen() -> ChatScreen {
    ChatScreen {
        composer: ComposerState::Overlay {
            name: "btw".to_owned(),
        },
        prompt: Some(ChatPrompt {
            id: BTW_PROMPT.to_owned(),
            kind: ChatPromptKind::Overlay,
            subject: "Side question".to_owned(),
            body: "what is 2+2? one word\n\nFour".to_owned(),
            options: vec![ChatOption {
                number: 1,
                label: "Close".to_owned(),
                description: None,
                selected: false,
            }],
            questions: Vec::new(),
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: None,
            adjust: None,
            preview: None,
        }),
    }
}

/// The `chat-model-picker` shot's screen: the 2.1.330 `/model` picker with
/// its five rows as the daemon reads them, the cursor on the current model,
/// Haiku, its last.
pub(super) fn model_picker_screen() -> ChatScreen {
    let options = [
        (
            1,
            "Default (recommended)",
            "Sonnet 5.5 · Efficient for routine tasks",
        ),
        (2, "Sonnet", "Sonnet 5.5 · Efficient for routine tasks"),
        (
            3,
            "Fable",
            "Fable 5.2 · Most capable for your hardest and longest-running tasks",
        ),
        (4, "Opus", "Opus 5.5 · Best for everyday, complex tasks"),
        (
            5,
            "Haiku",
            "Current · Haiku 5.5 · Fastest for quick answers",
        ),
    ]
    .into_iter()
    .map(|(number, label, description)| ChatOption {
        number,
        label: label.to_owned(),
        description: Some(description.to_owned()),
        selected: number == 5,
    })
    .collect();
    ChatScreen {
        composer: ComposerState::Dialog,
        prompt: Some(ChatPrompt {
            id: MODEL_PICKER_PROMPT.to_owned(),
            kind: ChatPromptKind::ModelPicker,
            subject: "Select model".to_owned(),
            body: String::new(),
            options,
            questions: Vec::new(),
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: Some(5),
            adjust: Some("Medium effort (default)".to_owned()),
            preview: None,
        }),
    }
}

/// The `summary` shot's lines over [`chat_reply`]'s entries: the ask, the
/// edit (drawn open) and the answer with the specs it started.
pub(super) fn summary_reply(session_id: &str, request_id: Option<String>) -> DaemonMessage {
    let line = |id: &str, from: &str, to: &str, text: &str| StretchLine {
        id: id.to_owned(),
        from_entry: from.to_owned(),
        to_entry: to.to_owned(),
        started_at: None,
        ended_at: None,
        text: text.to_owned(),
        source: SummarySource::Model,
    };
    DaemonMessage::Summary {
        session_id: session_id.to_owned(),
        lines: vec![
            line(
                "u1",
                "u1",
                "k1",
                "Asked to tighten the footer spacing and check the pill colours",
            ),
            line(
                SUMMARY_OPEN_LINE,
                "t1",
                "t2",
                "Read footer.rs and, once allowed, widened the pill gap from 6 px to 8 px",
            ),
            line(
                "a1",
                "a1",
                "live:m2",
                "Explained the new gap and started the footer specs",
            ),
        ],
        request_id,
    }
}

/// The `chat` shot's running work as of `now`: two subagents, the footer
/// specs' shell and a wakeup 4 minutes off.
pub(super) fn chat_work(now: DateTime<Utc>, session_id: &str) -> DaemonMessage {
    let sleeper = |id: &str, description: &str| WorkSubagent {
        id: id.to_owned(),
        description: description.to_owned(),
        agent_type: Some("general-purpose".to_owned()),
        since: Some(now - chrono::Duration::minutes(2)),
        from_screen: false,
    };
    DaemonMessage::ChatWork {
        session_id: session_id.to_owned(),
        subagents: vec![sleeper("a1", "Sleeper A"), sleeper("a2", "Sleeper B")],
        shells: vec![WorkShell {
            id: "b1".to_owned(),
            description: "Run the footer specs".to_owned(),
            command: Some("cargo nextest run footer".to_owned()),
            since: Some(now - chrono::Duration::minutes(3)),
            from_screen: false,
        }],
        wakeup_at: Some(now + chrono::Duration::minutes(4)),
        compacting_since: None,
        activity: Some("Commit the snapshot and push both repos".to_owned()),
    }
}

/// The `chat` shot's model pill: the model its session's main agent answers
/// with.
pub(super) fn chat_model(session_id: &str) -> DaemonMessage {
    DaemonMessage::ChatModel {
        session_id: session_id.to_owned(),
        model: Some("claude-opus-5-5".to_owned()),
        label: Some("Opus 5.5".to_owned()),
        effort: Some("high".to_owned()),
        switch_command: Some("/model".to_owned()),
    }
}
