//! The dialogs as Claude Code 2.1.346 draws them: every key hint in
//! lowercase (`enter to select`, `esc to cancel`, `tab to amend`), the
//! permission footer naming `ctrl+x r to report unwanted prompt`, and the
//! new-MCP-server footer's `esc to reject`.

use agent_api::{AnswerRefusal, Key, LineMatcher, ScreenExpect};
use protocol::{
    ChatAnswerKind, ChatPrompt, ChatPromptKind, ChatQuestionTab, ChatScreen, ComposerState,
};
use regex::Regex;

use super::{TYPE_SOMETHING, is_single_question_footer, read, recipe};
use crate::rules::screen_rules;

const SOLO: &str = include_str!("../../../daemon/src/screen/fixtures/claude--v2346-ask-solo.txt");
const MULTI_Q1: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2346-ask-multi-q1.txt");
const MULTI_Q2: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2346-ask-multi-q2.txt");
const MULTI_Q2_TICKED: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2346-ask-multi-q2-ticked.txt");
const REVIEW: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2346-ask-review.txt");
const PERMISSION: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2346-permission.txt");
const TRUST: &str = include_str!("../../../daemon/src/screen/fixtures/claude--v2346-trust.txt");
const MCP_SERVER: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2346-mcp-server.txt");
const REWIND: &str = include_str!("../../../daemon/src/screen/fixtures/claude--v2346-rewind.txt");
const REWIND_RESTORE: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2346-rewind-restore.txt");
const BTW_PENDING: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2346-btw-pending.txt");
const BTW: &str = include_str!("../../../daemon/src/screen/fixtures/claude--v2346-btw.txt");
const PLAN: &str = include_str!("../../../daemon/src/screen/fixtures/claude--v2346-plan.txt");
const TRANSCRIPT: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2346-transcript.txt");

/// How a capture reads.
fn screen_of(text: &str) -> ChatScreen {
    let rows: Vec<String> = text.lines().map(str::to_owned).collect();
    read(&rows)
}

/// The prompt a capture shows, the composer reading it as a dialog.
fn prompt_in(text: &str) -> ChatPrompt {
    let screen = screen_of(text);
    assert_eq!(screen.composer, ComposerState::Dialog, "{text}");
    let Some(prompt) = screen.prompt else {
        unreachable!("the capture shows no prompt:\n{text}");
    };
    prompt
}

/// The prompt an overlay capture shows, the composer reading it as the
/// overlay `name`.
fn overlay_prompt_in(text: &str, name: &str) -> ChatPrompt {
    let screen = screen_of(text);
    assert_eq!(
        screen.composer,
        ComposerState::Overlay {
            name: name.to_owned()
        },
        "{text}"
    );
    let Some(prompt) = screen.prompt else {
        unreachable!("the capture shows no prompt:\n{text}");
    };
    assert_eq!(prompt.kind, ChatPromptKind::Overlay);
    prompt
}

/// The options' labels, in order.
fn labels(prompt: &ChatPrompt) -> Vec<&str> {
    prompt
        .options
        .iter()
        .map(|option| option.label.as_str())
        .collect()
}

/// The options' selected flags, in order.
fn selected(prompt: &ChatPrompt) -> Vec<bool> {
    prompt
        .options
        .iter()
        .map(|option| option.selected)
        .collect()
}

fn tab(label: &str, answered: bool, current: bool) -> ChatQuestionTab {
    ChatQuestionTab {
        label: label.to_owned(),
        answered,
        current,
    }
}

fn steps(prompt: &ChatPrompt, answer: &ChatAnswerKind) -> Vec<(Vec<Key>, ScreenExpect)> {
    match recipe(prompt, answer) {
        Ok(recipe) => recipe
            .steps
            .into_iter()
            .map(|step| (step.keys, step.expect))
            .collect(),
        Err(refusal) => unreachable!("{answer:?} refused: {refusal:?}"),
    }
}

/// Whether one matcher hits `row`.
fn matcher_hits(matcher: &LineMatcher, row: &str) -> bool {
    match matcher {
        LineMatcher::Contains(text) => row.contains(text.as_str()),
        LineMatcher::Regex(pattern) => {
            let Ok(regex) = Regex::new(pattern) else {
                unreachable!("the rule's regex does not compile: {pattern}");
            };
            regex.is_match(row)
        }
        other => unreachable!("no row check for {other:?}"),
    }
}

/// Whether the rule `name` hits `row` alone: its matcher does and none of
/// its vetoes does.
fn rule_hits(name: &str, row: &str) -> bool {
    let Some(rule) = screen_rules().rules.iter().find(|rule| rule.name == name) else {
        unreachable!("no rule named {name}");
    };
    matcher_hits(&rule.matcher, row) && !rule.not.iter().any(|not| matcher_hits(not, row))
}

/// A capture's last non-blank row: the footer of every capture here.
fn footer_of(text: &str) -> &str {
    text.lines()
        .rev()
        .find(|row| !row.trim().is_empty())
        .unwrap_or_default()
}

#[test]
fn each_lowercase_footer_hits_its_rule() {
    let cases = [
        ("dialog_question", SOLO),
        ("dialog_question", MULTI_Q1),
        ("dialog_question", MULTI_Q2),
        ("dialog_question", MULTI_Q2_TICKED),
        ("dialog_permission", PERMISSION),
        ("dialog_trust", TRUST),
        ("dialog_trust", MCP_SERVER),
        ("overlay_rewind", REWIND),
        ("overlay_btw_pending", BTW_PENDING),
        ("overlay_btw", BTW),
    ];
    let missed: Vec<String> = cases
        .iter()
        .filter(|(name, text)| !rule_hits(name, footer_of(text)))
        .map(|(name, text)| format!("{name}: {:?}", footer_of(text)))
        .collect();
    assert!(
        missed.is_empty(),
        "footers no rule reads:\n{}",
        missed.join("\n")
    );
}

#[test]
fn the_permission_rule_takes_each_footer_layout() {
    for footer in [
        " Esc to cancel",
        " Esc to cancel · Tab to amend",
        " Esc to cancel · Tab to amend · ctrl+e to explain",
        " tab to amend · ctrl+x r to report unwanted prompt · esc to cancel",
        " esc to cancel · tab to amend",
        " ctrl+x r to report unwanted prompt · esc to cancel",
    ] {
        assert!(rule_hits("dialog_permission", footer), "{footer}");
    }
}

#[test]
fn a_lowercase_select_lists_footer_is_no_question() {
    let footer = "  ↑/↓ to navigate · enter to select · esc to go back";
    assert!(!rule_hits("dialog_question", footer));
}

#[test]
fn an_amend_footer_that_goes_back_is_no_permission() {
    let footer = " tab to amend · esc to go back";
    assert!(!rule_hits("dialog_permission", footer));
    let capture = PERMISSION.replace(footer_of(PERMISSION), footer);
    assert_ne!(
        screen_of(&capture).prompt.map(|prompt| prompt.kind),
        Some(ChatPromptKind::Permission)
    );
}

#[test]
fn a_single_question_reads_its_header_question_and_options() {
    let prompt = prompt_in(SOLO);
    assert_eq!(prompt.kind, ChatPromptKind::Question);
    assert_eq!(prompt.subject, "Which fruit?");
    assert_eq!(prompt.questions, vec![tab("Fruit", false, true)]);
    assert_eq!(labels(&prompt), ["Apple", "Pear", TYPE_SOMETHING]);
    assert!(!prompt.multi);
    assert_eq!(prompt.cursor, Some(1));
    assert_eq!(
        steps(&prompt, &ChatAnswerKind::Option { number: 1 }),
        [(vec![Key::Digit(1)], ScreenExpect::Any)]
    );
}

#[test]
fn a_multi_question_cards_first_question_reads_its_tabs() {
    let prompt = prompt_in(MULTI_Q1);
    assert_eq!(prompt.subject, "Which color?");
    assert_eq!(
        prompt.questions,
        vec![tab("Color", false, true), tab("Size", false, false)]
    );
    assert_eq!(labels(&prompt), ["Red", "Blue", TYPE_SOMETHING]);
    assert!(!prompt.multi);
}

#[test]
fn a_multi_select_question_reads_its_boxes_and_ticks() {
    let first = prompt_in(MULTI_Q2);
    assert_eq!(
        first.questions,
        vec![tab("Color", true, false), tab("Size", false, true)]
    );
    assert!(first.multi);
    assert_eq!(
        labels(&first),
        ["Small", "Large", TYPE_SOMETHING],
        "Next is no option"
    );
    assert_eq!(selected(&first), [false; 3]);
    assert_eq!(first.cursor, Some(1));
    let ticked = prompt_in(MULTI_Q2_TICKED);
    assert_eq!(selected(&ticked), [true, false, false]);
    assert_eq!(
        ticked.questions,
        vec![tab("Color", true, false), tab("Size", true, false)]
    );
}

#[test]
fn the_review_reads_each_header_and_its_answer() {
    let review = prompt_in(REVIEW);
    assert_eq!(review.kind, ChatPromptKind::Review);
    assert_eq!(review.body, "Color -> Red\nSize -> Small");
    assert_eq!(labels(&review), ["Submit answers", "Cancel"]);
}

#[test]
fn the_review_goes_back_to_the_last_question_by_the_left_arrow() {
    let review = prompt_in(REVIEW);
    assert_eq!(
        steps(&review, &ChatAnswerKind::Back),
        [(vec![Key::Left], ScreenExpect::Any)]
    );
    for answer in [
        ChatAnswerKind::Skip,
        ChatAnswerKind::Submit,
        ChatAnswerKind::Toggle { number: 1 },
    ] {
        assert!(
            matches!(recipe(&review, &answer), Err(AnswerRefusal::NotThisDialog)),
            "{answer:?}"
        );
    }
}

#[test]
fn the_permission_reads_its_subject_content_and_options() {
    let prompt = prompt_in(PERMISSION);
    assert_eq!(prompt.kind, ChatPromptKind::Permission);
    assert_eq!(prompt.subject, "Create probe-perm.txt");
    assert_eq!(prompt.body, "New-Item -ItemType File probe-perm.txt");
    assert_eq!(
        labels(&prompt),
        [
            "Yes",
            "Yes, and don\u{2019}t ask again for: New-Item *",
            "Yes, and switch to auto mode · auto mode handles these prompts for you",
            "No",
        ]
    );
    assert!(prompt.can_amend);
    assert_eq!(prompt.always_allow_tip.as_deref(), Some("New-Item *"));
}

#[test]
fn the_trust_prompt_reads_its_options() {
    let prompt = prompt_in(TRUST);
    assert_eq!(prompt.kind, ChatPromptKind::Trust);
    assert_eq!(labels(&prompt), ["No, exit", "Yes, I trust this folder"]);
}

#[test]
fn the_mcp_server_prompt_reads_its_options() {
    let prompt = prompt_in(MCP_SERVER);
    assert_eq!(prompt.kind, ChatPromptKind::McpServer);
    assert_eq!(prompt.subject, "probe");
    assert_eq!(
        labels(&prompt),
        [
            "Use this MCP server",
            "Use this and all future MCP servers in this project",
            "Continue without using this MCP server",
        ]
    );
}

#[test]
fn the_rewind_picker_reads_as_its_overlay() {
    let prompt = overlay_prompt_in(REWIND, "rewind");
    assert_eq!(prompt.subject, "Rewind");
    assert_eq!(
        labels(&prompt),
        ["Reply with just the word hi.", "(current)", "Close"]
    );
    assert_eq!(prompt.cursor, Some(2));
    let restore = overlay_prompt_in(REWIND_RESTORE, "rewind_restore");
    assert_eq!(restore.subject, "Rewind");
}

#[test]
fn a_side_question_reads_pending_and_answered() {
    let pending = overlay_prompt_in(BTW_PENDING, "btw_pending");
    assert_eq!(pending.subject, "Side question");
    assert_eq!(pending.body, "what is two plus two? answer in one word");
    let answered = overlay_prompt_in(BTW, "btw");
    assert_eq!(answered.subject, "Side question");
    assert_eq!(
        answered.body,
        "what is two plus two? answer in one word\n\nFour"
    );
}

#[test]
fn the_plan_and_transcript_still_read() {
    assert_eq!(prompt_in(PLAN).kind, ChatPromptKind::Plan);
    assert_eq!(
        overlay_prompt_in(TRANSCRIPT, "transcript").subject,
        "Transcript"
    );
}

/// `text` with its footer row (its last non-blank row) word-wrapped at
/// `width` columns as a narrow pane wraps it: each row breaks at the last
/// space that fits, every row indented by `indent`. Returns the capture
/// and the footer's rows.
fn wrapped(text: &str, width: usize, indent: &str) -> (String, Vec<String>) {
    let footer = footer_of(text);
    let mut rows: Vec<String> = Vec::new();
    for word in footer.split_whitespace() {
        match rows.last_mut() {
            Some(row) if row.chars().count() + 1 + word.chars().count() <= width => {
                row.push(' ');
                row.push_str(word);
            }
            _ => rows.push(format!("{indent}{word}")),
        }
    }
    (text.replacen(footer, &rows.join("\n"), 1), rows)
}

#[test]
fn a_wrapped_permission_footer_still_reads() {
    let wide = prompt_in(PERMISSION);
    let cases: [(usize, &[&str]); 4] = [
        (
            60,
            &[
                " tab to amend · ctrl+x r to report unwanted prompt · esc to",
                " cancel",
            ],
        ),
        (
            50,
            &[
                " tab to amend · ctrl+x r to report unwanted prompt",
                " · esc to cancel",
            ],
        ),
        (
            40,
            &[
                " tab to amend · ctrl+x r to report",
                " unwanted prompt · esc to cancel",
            ],
        ),
        (
            30,
            &[
                " tab to amend · ctrl+x r to",
                " report unwanted prompt · esc",
                " to cancel",
            ],
        ),
    ];
    for (width, expected) in cases {
        let (capture, rows) = wrapped(PERMISSION, width, " ");
        assert_eq!(rows, expected, "width {width}");
        assert!(
            rule_hits("dialog_permission", &rows[0]),
            "width {width}: {:?}",
            rows[0]
        );
        let prompt = prompt_in(&capture);
        assert_eq!(prompt.kind, ChatPromptKind::Permission, "width {width}");
        assert_eq!(prompt.subject, wide.subject, "width {width}");
        assert_eq!(labels(&prompt), labels(&wide), "width {width}");
        assert_eq!(prompt.options.len(), 4, "width {width}");
        assert!(prompt.can_amend, "width {width}");
    }
}

#[test]
fn a_wrapped_rewind_footer_still_reads_as_its_overlay() {
    let wide = overlay_prompt_in(REWIND, "rewind");
    let cases: [(usize, &[&str]); 3] = [
        (
            50,
            &["  ↑/↓ to navigate · enter to continue · esc to", "  cancel"],
        ),
        (
            40,
            &["  ↑/↓ to navigate · enter to continue ·", "  esc to cancel"],
        ),
        (
            30,
            &["  ↑/↓ to navigate · enter to", "  continue · esc to cancel"],
        ),
    ];
    for (width, expected) in cases {
        let (capture, rows) = wrapped(REWIND, width, "  ");
        assert_eq!(rows, expected, "width {width}");
        assert!(
            rows.iter().any(|row| rule_hits("overlay_rewind", row)),
            "width {width}: {rows:?}"
        );
        let prompt = overlay_prompt_in(&capture, "rewind");
        assert_eq!(prompt.subject, wide.subject, "width {width}");
        assert_eq!(prompt.body, wide.body, "width {width}");
        assert_eq!(labels(&prompt), labels(&wide), "width {width}");
        assert_eq!(prompt.cursor, wide.cursor, "width {width}");
    }
}

/// Numbered rows under no `Ask` bar, over a footer naming `enter to continue`.
const CONTINUE_FOOTER: &str = "\
 Which one?

 ❯ 1. Apple
   2. Pear

 ↑/↓ to navigate · enter to continue · esc to cancel
";

#[test]
fn a_footer_that_continues_is_no_question() {
    let cases: [(usize, &[&str]); 4] = [
        (
            200,
            &[" ↑/↓ to navigate · enter to continue · esc to cancel"],
        ),
        (
            50,
            &[" ↑/↓ to navigate · enter to continue · esc to", " cancel"],
        ),
        (
            40,
            &[" ↑/↓ to navigate · enter to continue ·", " esc to cancel"],
        ),
        (
            30,
            &[" ↑/↓ to navigate · enter to", " continue · esc to cancel"],
        ),
    ];
    for (width, expected) in cases {
        let (capture, rows) = wrapped(CONTINUE_FOOTER, width, " ");
        assert_eq!(rows, expected, "width {width}");
        let lines: Vec<String> = capture.lines().map(str::to_owned).collect();
        let Some(footer) = lines.iter().position(|row| *row == rows[0]) else {
            unreachable!("no footer row in:\n{capture}");
        };
        assert!(!is_single_question_footer(&lines, footer), "width {width}");
        assert_ne!(
            screen_of(&capture).prompt.map(|prompt| prompt.kind),
            Some(ChatPromptKind::Question),
            "width {width}"
        );
    }
}
