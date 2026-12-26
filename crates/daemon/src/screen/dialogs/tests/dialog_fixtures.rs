//! The fixture-driven test that every captured screen reads as its dialog.

use protocol::{ChatPromptKind, ComposerState};

use super::dialog_cases::{
    AUTO_MODE_OPTIONS, AUTO_MODE_TITLE, BASH_OPTIONS, BASH_SUBJECT, CLIPPED_LAZY_TITLE,
    CLIPPED_TITLE_40, CLIPPED_TITLE_60, COLOUR_OPTIONS, COLOUR_TABS, DISMISSED_SUBJECT,
    EXPLAINED_SUBJECT, Expected, FILE_OPTIONS, FULLSCREEN_TITLE, GRID_PREVIEW, HEADS_UP_SUBJECT,
    HELPFUL_OPTIONS, LAYOUT_OPTIONS, LAYOUT3_OPTIONS, LIST_PREVIEW, LONG_QUESTION, NIGHTLY_SUBJECT,
    OFFER_OPTIONS, OFFER_TITLE, PICKER_MODELS, PLAN_OPTIONS, PREVIEW_W120_QUESTION, Q1_OPTIONS,
    Q1_SUBJECT, Q1_TABS, Q2_OPTIONS, Q2_SUBJECT, Q2_TICKED_TABS, REVIEW_BODY, SIX_BODY,
    SIX_SUBJECT, SIX_YOU_SHOULD_KNOW, STYLE_OPTIONS, STYLE_TABS, SWITCH_BODY, UNDERSTOOD_OPTIONS,
    V2330_GUTTER_REVIEW_BODY, V2330_PICKER_MODELS, V2330_REVIEW_BODY, V2330_WIDE_REVIEW_BODY,
    V2339_LONG, V2339_MULTI, V2339_SOLO, V2339_TYPED, closable, closable_with, mcp_servers,
    mismatch, permission, previewed,
};
use super::support::{dialog, no_prompt, question, read_capture};

/// An overlay named `name`.
fn overlay(name: &str) -> Expected {
    no_prompt(ComposerState::Overlay {
        name: name.to_owned(),
    })
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one row per capture; the table is the test"
)]
fn every_fixture_reads_its_dialog() {
    use ChatPromptKind::{Confirm, HeadsUp, McpServer, ModelPicker, Plan, Review, Trust};
    use ComposerState::{Draft, Ready, Working};
    let picker = |cursor: u32, adjust: Option<&'static str>| Expected {
        adjust,
        ..dialog(ModelPicker, "Select model", &PICKER_MODELS, Some(cursor))
    };
    // A Rewind picker's body: its heading alone, and with the scroll
    // mark's count in a second paragraph.
    let rewind_body = "Restore the code and/or conversation to the point before…";
    let rewind_scrolled = "Restore the code and/or conversation to the point before…\n\n\
                               2 earlier messages are in the terminal.";
    // The choice screen for the code-changing message of the 2.1.330
    // captures, with the cursor on Restore code and conversation.
    let confirm_body = "Restore to the point before you sent this message:\n\
                            WRITEFILE please create cats.md\n\n\
                            (52s ago)\n\
                            The conversation goes back to before this message.\n\
                            The code will be restored -3 in cats.md.\n\
                            ⚠ Restored files go back whole, losing later changes by anyone. \
                            Bash changes to other files are not undone.";
    let v140_models: [(u32, &str); 10] = [
        (1, "Default (recommended)"),
        (2, "Opus 5.5"),
        (3, "Fable 5.1"),
        (4, "Sonnet 5.5"),
        (5, "Haiku 5.5"),
        (6, "Haiku 4.5"),
        (7, "Sonnet 5"),
        (8, "Opus 5"),
        (9, "Fable 5"),
        (10, "Opus 4.8"),
    ];
    let menu_models: [(u32, &str); 5] = [
        (1, "Default (recommended)"),
        (2, "Opus (1M context)"),
        (3, "Fable"),
        (4, "Sonnet"),
        (5, "Haiku"),
    ];
    let mut q2_typed = Q2_OPTIONS.to_vec();
    q2_typed[4] = (5, "fuzz tests");
    let mut amend_open = BASH_OPTIONS.to_vec();
    amend_open[0] = (1, "Yes, and tell Claude what to do next");
    let mut amend_typed = BASH_OPTIONS.to_vec();
    amend_typed[0] = (1, "Yes, but print 6*8 instead");
    let mut plan_typed = PLAN_OPTIONS.to_vec();
    plan_typed[2] = (3, "also test div(6, 3) == 2");
    let dismissed_hint: [(u32, &str); 5] = [
        (1, "That was helpful"),
        (2, "Not relevant"),
        (3, "Couldn’t understand"),
        (4, "Turn off suggestions"),
        (0, "Dismiss"),
    ];
    let dismissed_after_learn_more: [(u32, &str); 3] = [
        (1, "That was helpful"),
        (2, "Didn’t understand"),
        (0, "Dismiss"),
    ];
    let explained_options: [(u32, &str); 3] = [
        (1, "Understood"),
        (2, "Chat in main session"),
        (0, "Dismiss"),
    ];
    let v2330 = |tabs: Vec<(&'static str, bool, bool)>, body: &'static str| Expected {
        tabs,
        body: Some(body),
        ..dialog(
            Review,
            "Review your answers",
            &[(1, "Submit answers"), (2, "Cancel")],
            Some(1),
        )
    };
    let cases: Vec<(&str, &str, Expected)> = vec![
        (
            "v21-perm-bash",
            include_str!("../../fixtures/v21-perm-bash.txt"),
            permission("notes.txt", &FILE_OPTIONS, None),
        ),
        (
            "v22-perm-bash",
            include_str!("../../fixtures/v22-perm-bash.txt"),
            permission(BASH_SUBJECT, &BASH_OPTIONS, Some("python *")),
        ),
        (
            "c23-perm-bash",
            include_str!("../../fixtures/c23-perm-bash.txt"),
            permission(BASH_SUBJECT, &BASH_OPTIONS, Some("python *")),
        ),
        (
            "c52-edit-perm",
            include_str!("../../fixtures/c52-edit-perm.txt"),
            permission("calc.py", &FILE_OPTIONS, None),
        ),
        (
            "v2319-edit-perm-session-rule",
            include_str!("../../fixtures/v2319-edit-perm-session-rule.txt"),
            permission("hello.txt", &FILE_OPTIONS, None),
        ),
        (
            "claude--permission-bash",
            include_str!("../../fixtures/claude--permission-bash.txt"),
            permission(
                "mkfifo fixture-fifo",
                &[
                    (1, "Yes"),
                    (
                        2,
                        "Yes, and don\u{2019}t ask again for: mkfifo fixture-fifo *",
                    ),
                    (3, "No"),
                ],
                Some("mkfifo fixture-fifo *"),
            ),
        ),
        (
            "v23-amend-open",
            include_str!("../../fixtures/v23-amend-open.txt"),
            Expected {
                can_amend: false,
                ..permission(BASH_SUBJECT, &amend_open, Some("python *"))
            },
        ),
        (
            "v24-amend-typed",
            include_str!("../../fixtures/v24-amend-typed.txt"),
            Expected {
                can_amend: false,
                ..permission(BASH_SUBJECT, &amend_typed, Some("python *"))
            },
        ),
        (
            "v51-plan-dialog",
            include_str!("../../fixtures/v51-plan-dialog.txt"),
            dialog(Plan, "Add div to calc.py", &PLAN_OPTIONS, Some(1)),
        ),
        (
            "v52-plan-feedback-open",
            include_str!("../../fixtures/v52-plan-feedback-open.txt"),
            dialog(Plan, "Add div to calc.py", &PLAN_OPTIONS, Some(3)),
        ),
        (
            "v53-plan-feedback-typed",
            include_str!("../../fixtures/v53-plan-feedback-typed.txt"),
            dialog(Plan, "Add div to calc.py", &plan_typed, Some(3)),
        ),
        (
            "v01-start",
            include_str!("../../fixtures/v01-start.txt"),
            dialog(
                Trust,
                r"C:\Users\lefto\AppData\Local\Temp\claude\X--dev-rustling-tulip\2d069daa-1f0f-43ac-84d8-a6a2a11ed017\scratchpad\lab\vanilla",
                &[(1, "No, exit"), (2, "Yes, I trust this folder")],
                Some(1),
            ),
        ),
        (
            "claude--trust-prompt",
            include_str!("../../fixtures/claude--trust-prompt.txt"),
            dialog(
                Trust,
                "/tmp/claude-1000/-var-home-altan-playground-collie/bad3b8de-6e92-4541-b9cc-4af710c91d88/scratchpad/fixture-sandbox",
                &[(1, "Yes, I trust this folder"), (2, "No, exit")],
                Some(1),
            ),
        ),
        (
            "claude--mcp-server-prompt",
            include_str!("../../fixtures/claude--mcp-server-prompt.txt"),
            Expected {
                body: Some(
                    "MCP servers may execute code or access system resources. All tool \
                         calls require approval. Learn more in the MCP\ndocumentation.",
                ),
                ..dialog(
                    McpServer,
                    "rt-driver",
                    &[
                        (1, "Use this MCP server"),
                        (2, "Use this and all future MCP servers in this project"),
                        (3, "Continue without using this MCP server"),
                    ],
                    Some(3),
                )
            },
        ),
        (
            "v330-auto-mode",
            include_str!("../../fixtures/v330-auto-mode.txt"),
            Expected {
                body: Some(
                    "Auto mode lets Claude handle permission prompts automatically. Claude \
                         checks each tool call for risky actions and\nprompt injection before \
                         executing, runs the ones it assesses as lower-risk, and blocks the rest.",
                ),
                ..dialog(Confirm, AUTO_MODE_TITLE, &AUTO_MODE_OPTIONS, Some(1))
            },
        ),
        (
            "v330-auto-mode-down",
            include_str!("../../fixtures/v330-auto-mode-down.txt"),
            dialog(Confirm, AUTO_MODE_TITLE, &AUTO_MODE_OPTIONS, Some(2)),
        ),
        (
            "v330-auto-mode-w60",
            include_str!("../../fixtures/v330-auto-mode-w60.txt"),
            dialog(Confirm, AUTO_MODE_TITLE, &AUTO_MODE_OPTIONS, Some(2)),
        ),
        (
            "v330-mcp-servers",
            include_str!("../../fixtures/v330-mcp-servers.txt"),
            Expected {
                body: Some(
                    "Select any you wish to enable.\n\nMCP servers may execute code or access \
                         system resources. All tool calls require approval. Learn more in the \
                         MCP\ndocumentation.",
                ),
                ..mcp_servers(&[1, 2, 3], 1)
            },
        ),
        (
            "v330-mcp-servers-down",
            include_str!("../../fixtures/v330-mcp-servers-down.txt"),
            mcp_servers(&[1, 2, 3], 2),
        ),
        (
            "v330-mcp-servers-toggled",
            include_str!("../../fixtures/v330-mcp-servers-toggled.txt"),
            mcp_servers(&[1, 3], 2),
        ),
        (
            "v330-mcp-servers-on-enable",
            include_str!("../../fixtures/v330-mcp-servers-on-enable.txt"),
            // The cursor on `Enable selected`, the row after the last server.
            mcp_servers(&[1, 3], 4),
        ),
        (
            "v330-mcp-servers-w60",
            include_str!("../../fixtures/v330-mcp-servers-w60.txt"),
            mcp_servers(&[1, 3], 3),
        ),
        (
            "v330-mcp-servers-6-synthesized",
            include_str!("../../fixtures/v330-mcp-servers-6-synthesized.txt"),
            // A windowed list: no server is offered, so nothing is answered.
            Expected {
                multi: true,
                ..dialog(
                    McpServer,
                    "6 new MCP servers found in this project",
                    &[],
                    None,
                )
            },
        ),
        (
            "v330-auto-mode-hint-synthesized",
            include_str!("../../fixtures/v330-auto-mode-hint-synthesized.txt"),
            dialog(Confirm, AUTO_MODE_TITLE, &AUTO_MODE_OPTIONS, Some(1)),
        ),
        (
            "v152-learn-more",
            include_str!("../../fixtures/v152-learn-more.txt"),
            Expected {
                composer: Ready,
                ..dialog(
                    HeadsUp,
                    HEADS_UP_SUBJECT,
                    &[
                        (1, "Understood"),
                        (2, "Chat in main session"),
                        (0, "Dismiss"),
                    ],
                    None,
                )
            },
        ),
        (
            // made by hand from v152-learn-more; the 2.1.330 offers capture the same collapsed notice
            "v152-heads-up-collapsed",
            include_str!("../../fixtures/v152-heads-up-collapsed.txt"),
            Expected {
                composer: Ready,
                ..dialog(
                    HeadsUp,
                    HEADS_UP_SUBJECT,
                    &[(1, "Learn more"), (2, "Knew this already"), (0, "Dismiss")],
                    None,
                )
            },
        ),
        (
            "v2319-heads-up-dismissed",
            include_str!("../../fixtures/v2319-heads-up-dismissed.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, DISMISSED_SUBJECT, &dismissed_hint, None)
            },
        ),
        (
            "v2319-heads-up-dismissed-w120",
            include_str!("../../fixtures/v2319-heads-up-dismissed-w120.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, DISMISSED_SUBJECT, &dismissed_hint, None)
            },
        ),
        (
            "v2319-heads-up-dismissed-w60",
            include_str!("../../fixtures/v2319-heads-up-dismissed-w60.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, DISMISSED_SUBJECT, &dismissed_hint, None)
            },
        ),
        (
            "v2319-heads-up-explained-dismissed",
            include_str!("../../fixtures/v2319-heads-up-explained-dismissed.txt"),
            Expected {
                composer: Ready,
                ..dialog(
                    HeadsUp,
                    DISMISSED_SUBJECT,
                    &dismissed_after_learn_more,
                    None,
                )
            },
        ),
        (
            "v2319-heads-up-explained",
            include_str!("../../fixtures/v2319-heads-up-explained.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, EXPLAINED_SUBJECT, &explained_options, None)
            },
        ),
        (
            "v2319-heads-up-offer-w40-synthesized",
            include_str!("../../fixtures/v2319-heads-up-offer-w40-synthesized.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, EXPLAINED_SUBJECT, &explained_options, None)
            },
        ),
        (
            "v2319-heads-up-quoted-synthesized",
            include_str!("../../fixtures/v2319-heads-up-quoted-synthesized.txt"),
            no_prompt(Ready),
        ),
        (
            "v2319-heads-up-one-moment",
            include_str!("../../fixtures/v2319-heads-up-one-moment.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2330-heads-up-offer-60x20-clipped",
            include_str!("../../fixtures/claude--v2330-heads-up-offer-60x20-clipped.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, CLIPPED_TITLE_60, &[], None)
            },
        ),
        (
            "claude--v2330-heads-up-offer-40x16-clipped",
            include_str!("../../fixtures/claude--v2330-heads-up-offer-40x16-clipped.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, CLIPPED_TITLE_40, &[], None)
            },
        ),
        (
            "claude--v2330-heads-up-offer-60x20-after-ctrlx-tab",
            include_str!("../../fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, "", &OFFER_OPTIONS, None)
            },
        ),
        (
            "claude--v2330-heads-up-explanation-lazy-60x20-clipped-top",
            include_str!(
                "../../fixtures/claude--v2330-heads-up-explanation-lazy-60x20-clipped-top.txt"
            ),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, CLIPPED_LAZY_TITLE, &[], None)
            },
        ),
        (
            "claude--v2330-heads-up-explanation-60x20-clipped",
            include_str!("../../fixtures/claude--v2330-heads-up-explanation-60x20-clipped.txt"),
            Expected {
                composer: Ready,
                ..dialog(
                    HeadsUp,
                    "",
                    &[(1, "Understood"), (2, "Chat in main session")],
                    None,
                )
            },
        ),
        (
            "claude--v2330-heads-up-explanation-short-100x20-focused",
            include_str!(
                "../../fixtures/claude--v2330-heads-up-explanation-short-100x20-focused.txt"
            ),
            Expected {
                composer: Ready,
                ..dialog(
                    HeadsUp,
                    "",
                    &[
                        (1, "Understood"),
                        (2, "Chat in main session"),
                        (0, "Dismiss"),
                    ],
                    None,
                )
            },
        ),
        (
            "claude--v2330-heads-up-explanation-scrolled-40x16",
            include_str!("../../fixtures/claude--v2330-heads-up-explanation-scrolled-40x16.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, "", &[], None)
            },
        ),
        (
            "claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused",
            include_str!(
                "../../fixtures/claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused.txt"
            ),
            Expected {
                composer: Draft,
                ..dialog(HeadsUp, CLIPPED_TITLE_60, &[], None)
            },
        ),
        (
            "claude--v2330-heads-up-agent-view-60x20-with-offer",
            include_str!("../../fixtures/claude--v2330-heads-up-agent-view-60x20-with-offer.txt"),
            no_prompt(Draft),
        ),
        (
            "claude--v2330-heads-up-offer-inline-60x40-idle",
            include_str!("../../fixtures/claude--v2330-heads-up-offer-inline-60x40-idle.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, OFFER_TITLE, &OFFER_OPTIONS, None)
            },
        ),
        (
            "claude--v2330-heads-up-offer-60x40-fullscreen",
            include_str!("../../fixtures/claude--v2330-heads-up-offer-60x40-fullscreen.txt"),
            Expected {
                composer: Working,
                ..dialog(HeadsUp, FULLSCREEN_TITLE, &OFFER_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-offer-inline-59x43",
            include_str!("../../fixtures/claude--v2358-heads-up-offer-inline-59x43.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, SIX_SUBJECT, &OFFER_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-you-should-know-fullscreen-59x43",
            include_str!(
                "../../fixtures/claude--v2358-heads-up-you-should-know-fullscreen-59x43.txt"
            ),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, SIX_YOU_SHOULD_KNOW, &OFFER_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-explanation-inline-59x43",
            include_str!("../../fixtures/claude--v2358-heads-up-explanation-inline-59x43.txt"),
            Expected {
                composer: Ready,
                body: Some(SIX_BODY),
                ..dialog(HeadsUp, SIX_SUBJECT, &UNDERSTOOD_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-one-moment-inline-59x43",
            include_str!("../../fixtures/claude--v2358-heads-up-one-moment-inline-59x43.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2358-heads-up-dismissed-inline-59x43",
            include_str!("../../fixtures/claude--v2358-heads-up-dismissed-inline-59x43.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, DISMISSED_SUBJECT, &HELPFUL_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-dismissed-inline-40x43",
            include_str!("../../fixtures/claude--v2358-heads-up-dismissed-inline-40x43.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, DISMISSED_SUBJECT, &HELPFUL_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-explanation-fullscreen-60x20-clipped",
            include_str!(
                "../../fixtures/claude--v2358-heads-up-explanation-fullscreen-60x20-clipped.txt"
            ),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, NIGHTLY_SUBJECT, &[], None)
            },
        ),
        (
            "claude--v2358-heads-up-offer-effort-row-59",
            include_str!("../../fixtures/claude--v2358-heads-up-offer-effort-row-59.txt"),
            Expected {
                composer: Working,
                ..dialog(HeadsUp, SIX_SUBJECT, &OFFER_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-offer-draft-row-59",
            include_str!("../../fixtures/claude--v2358-heads-up-offer-draft-row-59.txt"),
            Expected {
                composer: Draft,
                ..dialog(HeadsUp, NIGHTLY_SUBJECT, &OFFER_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-offer-under-mod-row-59",
            include_str!("../../fixtures/claude--v2358-heads-up-offer-under-mod-row-59.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, SIX_SUBJECT, &OFFER_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-offer-over-mod-row-59",
            include_str!("../../fixtures/claude--v2358-heads-up-offer-over-mod-row-59.txt"),
            Expected {
                composer: Ready,
                ..dialog(HeadsUp, SIX_SUBJECT, &OFFER_OPTIONS, None)
            },
        ),
        (
            "claude--v2358-heads-up-quoted-in-code-block-59",
            include_str!("../../fixtures/claude--v2358-heads-up-quoted-in-code-block-59.txt"),
            no_prompt(Ready),
        ),
        (
            "v95-rewind",
            include_str!("../../fixtures/v95-rewind.txt"),
            Expected {
                body: Some(rewind_scrolled),
                ..closable_with(
                    "rewind",
                    "Rewind",
                    &[
                        (
                            3,
                            "Use the AskUserQuestion tool once, with three questions: (1) single choice, header \"Next fn\": which function to add next (su…",
                        ),
                        (
                            4,
                            "Plan adding a div(a, b) function to calc.py plus one pytest test that division by zero raises ZeroDivisionError. Keep the pl…",
                        ),
                        (
                            5,
                            "when you finish, also tell me how many lines calc.py has",
                        ),
                        (6, "and a second queued message"),
                        (
                            7,
                            "Do three things in parallel in one message: (a) start a background Bash command with run_in_background: python -c \"import ti…",
                        ),
                        (8, "! git status --short"),
                        (
                            9,
                            "Without using any tools, write a numbered list of 40 short fruit facts, one line each, then one closing sentence.",
                        ),
                        (10, "(current)"),
                        (11, "Close"),
                    ],
                    Some(10),
                )
            },
        ),
        (
            "v96-ctrl-o",
            include_str!("../../fixtures/v96-ctrl-o.txt"),
            closable("transcript", "Transcript"),
        ),
        (
            "v140-model-picker",
            include_str!("../../fixtures/v140-model-picker.txt"),
            Expected {
                adjust: Some("High effort"),
                ..dialog(ModelPicker, "Select model", &v140_models, Some(1))
            },
        ),
        (
            "claude--menu-model-picker",
            include_str!("../../fixtures/claude--menu-model-picker.txt"),
            Expected {
                adjust: Some("Medium effort"),
                ..dialog(ModelPicker, "Select model", &menu_models, Some(1))
            },
        ),
        (
            "claude--v2.1.329-model-picker",
            include_str!("../../fixtures/claude--v2.1.329-model-picker.txt"),
            picker(1, Some("High effort")),
        ),
        (
            "claude--v2.1.329-model-picker-on-sonnet",
            include_str!("../../fixtures/claude--v2.1.329-model-picker-on-sonnet.txt"),
            picker(4, Some("Medium effort (default)")),
        ),
        (
            "claude--v2.1.329-model-picker-after-session-switch",
            include_str!("../../fixtures/claude--v2.1.329-model-picker-after-session-switch.txt"),
            picker(4, Some("Medium effort (default)")),
        ),
        (
            "claude--v2.1.329-model-picker-effort-left",
            include_str!("../../fixtures/claude--v2.1.329-model-picker-effort-left.txt"),
            picker(2, Some("High effort")),
        ),
        (
            "claude--v2.1.329-model-picker-effort-right",
            include_str!("../../fixtures/claude--v2.1.329-model-picker-effort-right.txt"),
            picker(2, Some("xHigh effort")),
        ),
        (
            "claude--v2.1.329-model-picker-before-esc",
            include_str!("../../fixtures/claude--v2.1.329-model-picker-before-esc.txt"),
            picker(5, Some("High effort")),
        ),
        (
            "claude--v2.1.329-model-switch-dialog-go-back",
            include_str!("../../fixtures/claude--v2.1.329-model-switch-dialog-go-back.txt"),
            picker(4, Some("Medium effort (default)")),
        ),
        (
            "claude--v2.1.329-model-picker-more-models",
            include_str!("../../fixtures/claude--v2.1.329-model-picker-more-models.txt"),
            picker(6, None),
        ),
        (
            "claude--v2.1.329-model-picker-more-models-right",
            include_str!("../../fixtures/claude--v2.1.329-model-picker-more-models-right.txt"),
            picker(6, None),
        ),
        (
            "claude--v2330-model-picker",
            include_str!("../../fixtures/claude--v2330-model-picker.txt"),
            Expected {
                adjust: Some("Medium effort (default)"),
                ..dialog(ModelPicker, "Select model", &V2330_PICKER_MODELS, Some(5))
            },
        ),
        (
            "claude--v2330-model-picker-down",
            include_str!("../../fixtures/claude--v2330-model-picker-down.txt"),
            Expected {
                adjust: Some("Medium effort (default)"),
                ..dialog(ModelPicker, "Select model", &V2330_PICKER_MODELS, Some(1))
            },
        ),
        (
            "claude--v2.1.329-model-typed-during-turn-0.7s",
            include_str!("../../fixtures/claude--v2.1.329-model-typed-during-turn-0.7s.txt"),
            picker(2, Some("High effort")),
        ),
        (
            "claude--v2.1.329-model-typed-during-turn-2.7s",
            include_str!("../../fixtures/claude--v2.1.329-model-typed-during-turn-2.7s.txt"),
            picker(2, Some("High effort")),
        ),
        (
            "claude--v2.1.329-model-switch-dialog",
            include_str!("../../fixtures/claude--v2.1.329-model-switch-dialog.txt"),
            Expected {
                body: Some(SWITCH_BODY),
                ..dialog(
                    Confirm,
                    "Switch model?",
                    &[(1, "Yes, switch to Opus 5.5"), (2, "No, go back")],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2.1.329-model-esc",
            include_str!("../../fixtures/claude--v2.1.329-model-esc.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2.1.329-model-more-models-esc",
            include_str!("../../fixtures/claude--v2.1.329-model-more-models-esc.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2.1.329-model-session-only-switch",
            include_str!("../../fixtures/claude--v2.1.329-model-session-only-switch.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2.1.329-model-s-on-current",
            include_str!("../../fixtures/claude--v2.1.329-model-s-on-current.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2.1.329-model-switch-dialog-yes",
            include_str!("../../fixtures/claude--v2.1.329-model-switch-dialog-yes.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2.1.329-model-effort-left-s",
            include_str!("../../fixtures/claude--v2.1.329-model-effort-left-s.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2.1.329-model-effort-right-s",
            include_str!("../../fixtures/claude--v2.1.329-model-effort-right-s.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2.1.329-effort-status",
            include_str!("../../fixtures/claude--v2.1.329-effort-status.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2.1.329-model-typed-during-turn-esc",
            include_str!("../../fixtures/claude--v2.1.329-model-typed-during-turn-esc.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2.1.329-model-during-turn-1s",
            include_str!("../../fixtures/claude--v2.1.329-model-during-turn-1s.txt"),
            no_prompt(Working),
        ),
        (
            "claude--v2.1.329-model-during-turn-3s",
            include_str!("../../fixtures/claude--v2.1.329-model-during-turn-3s.txt"),
            no_prompt(Working),
        ),
        (
            "v141-btw",
            include_str!("../../fixtures/v141-btw.txt"),
            Expected {
                body: Some("what is 2+2\n\n4"),
                ..closable("btw", "Side question")
            },
        ),
        (
            "claude--v2330-transcript-overlay",
            include_str!("../../fixtures/claude--v2330-transcript-overlay.txt"),
            closable("transcript", "Transcript"),
        ),
        (
            "claude--v2330-transcript-overlay-search",
            include_str!("../../fixtures/claude--v2330-transcript-overlay-search.txt"),
            closable("transcript_search", "Transcript search"),
        ),
        (
            "claude--v2330-transcript-overlay-search-match",
            include_str!("../../fixtures/claude--v2330-transcript-overlay-search-match.txt"),
            closable("transcript", "Transcript"),
        ),
        (
            "claude--v2330-transcript-overlay-shortcuts",
            include_str!("../../fixtures/claude--v2330-transcript-overlay-shortcuts.txt"),
            closable("transcript_shortcuts", "Transcript shortcuts"),
        ),
        (
            "claude--v2330-rewind-picker",
            include_str!("../../fixtures/claude--v2330-rewind-picker.txt"),
            Expected {
                body: Some(rewind_body),
                ..closable_with(
                    "rewind",
                    "Rewind",
                    &[
                        (
                            1,
                            "Call the AskUserQuestion tool once: one question \"Which layout?\", header \"Layout\", two options \"Grid\" and \"Li…",
                        ),
                        (2, "Reply with the single word: ok"),
                        (3, "(current)"),
                        (4, "Close"),
                    ],
                    Some(3),
                )
            },
        ),
        (
            "claude--v2330-rewind-picker-up",
            include_str!("../../fixtures/claude--v2330-rewind-picker-up.txt"),
            Expected {
                body: Some(rewind_body),
                ..closable_with(
                    "rewind",
                    "Rewind",
                    &[
                        (
                            1,
                            "Call the AskUserQuestion tool once: one question \"Which layout?\", header \"Layout\", two options \"Grid\" and \"Li…",
                        ),
                        (2, "Reply with the single word: ok"),
                        (3, "(current)"),
                        (4, "Close"),
                    ],
                    Some(2),
                )
            },
        ),
        (
            "claude--v2330-rewind-picker-code",
            include_str!("../../fixtures/claude--v2330-rewind-picker-code.txt"),
            Expected {
                body: Some(rewind_body),
                ..closable_with(
                    "rewind",
                    "Rewind",
                    &[
                        (1, "WRITEFILE please create cats.md"),
                        (2, "say ok"),
                        (3, "(current)"),
                        (4, "Close"),
                    ],
                    Some(3),
                )
            },
        ),
        (
            "claude--v2330-rewind-picker-code-up2",
            include_str!("../../fixtures/claude--v2330-rewind-picker-code-up2.txt"),
            Expected {
                body: Some(rewind_body),
                ..closable_with(
                    "rewind",
                    "Rewind",
                    &[
                        (1, "WRITEFILE please create cats.md"),
                        (2, "say ok"),
                        (3, "(current)"),
                        (4, "Close"),
                    ],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2330-rewind-confirm",
            include_str!("../../fixtures/claude--v2330-rewind-confirm.txt"),
            Expected {
                body: Some(
                    "Restore to the point before you sent this message:\n\
                         Reply with the single word: ok\n\n\
                         (17s ago)\n\
                         The conversation goes back to before this message.\n\
                         The code will be unchanged.",
                ),
                ..closable_with(
                    "rewind_restore",
                    "Rewind",
                    &[
                        (1, "Restore conversation"),
                        (2, "Summarize from here"),
                        (3, "Summarize up to here"),
                        (4, "Never mind"),
                        (5, "Close"),
                    ],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2330-rewind-confirm-code",
            include_str!("../../fixtures/claude--v2330-rewind-confirm-code.txt"),
            Expected {
                body: Some(confirm_body),
                ..closable_with(
                    "rewind_restore",
                    "Rewind",
                    &[
                        (1, "Restore code and conversation"),
                        (2, "Restore conversation"),
                        (3, "Restore code"),
                        (4, "Summarize from here"),
                        (5, "Summarize up to here"),
                        (6, "Never mind"),
                        (7, "Close"),
                    ],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2330-rewind-confirm-code-down",
            include_str!("../../fixtures/claude--v2330-rewind-confirm-code-down.txt"),
            closable_with(
                "rewind_restore",
                "Rewind",
                &[
                    (1, "Restore code and conversation"),
                    (2, "Restore conversation"),
                    (3, "Restore code"),
                    (4, "Summarize from here"),
                    (5, "Summarize up to here"),
                    (6, "Never mind"),
                    (7, "Close"),
                ],
                Some(2),
            ),
        ),
        (
            "claude--v2330-rewind-enter-current",
            include_str!("../../fixtures/claude--v2330-rewind-enter-current.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2330-rewind-restored-conversation",
            include_str!("../../fixtures/claude--v2330-rewind-restored-conversation.txt"),
            no_prompt(Draft),
        ),
        (
            "claude--v2330-rewind-restored-code-and-conversation",
            include_str!("../../fixtures/claude--v2330-rewind-restored-code-and-conversation.txt"),
            no_prompt(Draft),
        ),
        (
            "claude--v2330-btw-pending",
            include_str!("../../fixtures/claude--v2330-btw-pending.txt"),
            Expected {
                body: Some("what is 2+2? one word"),
                ..closable("btw_pending", "Side question")
            },
        ),
        (
            "claude--v2330-btw-answer",
            include_str!("../../fixtures/claude--v2330-btw-answer.txt"),
            Expected {
                body: Some("what is 2+2? one word\n\nFour"),
                ..closable("btw", "Side question")
            },
        ),
        (
            "v03-ready",
            include_str!("../../fixtures/v03-ready.txt"),
            no_prompt(Ready),
        ),
        (
            "v03-ready-quoting-review",
            include_str!("../../fixtures/v03-ready-quoting-review--synthesized.txt"),
            no_prompt(Ready),
        ),
        (
            "v03-ready-draft-under-review-quote",
            include_str!("../../fixtures/v03-ready-draft-under-review-quote--synthesized.txt"),
            no_prompt(Draft),
        ),
        (
            "v03-ready-draft-submit-under-review-quote",
            include_str!(
                "../../fixtures/v03-ready-draft-submit-under-review-quote--synthesized.txt"
            ),
            no_prompt(Draft),
        ),
        (
            "claude--fresh-idle",
            include_str!("../../fixtures/claude--fresh-idle.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--suggestion",
            include_str!("../../fixtures/claude--suggestion.txt"),
            no_prompt(ComposerState::Suggestion {
                text: "write todo.py".to_owned(),
            }),
        ),
        (
            "claude--suggestion-typed",
            include_str!("../../fixtures/claude--suggestion-typed.txt"),
            no_prompt(Draft),
        ),
        (
            "claude--done",
            include_str!("../../fixtures/claude--done.txt"),
            no_prompt(ComposerState::Suggestion {
                text: "cat hello.txt to verify".to_owned(),
            }),
        ),
        (
            "v71-agents-running",
            include_str!("../../fixtures/v71-agents-running.txt"),
            no_prompt(Working),
        ),
        (
            "v110-paste-3lines",
            include_str!("../../fixtures/v110-paste-3lines.txt"),
            no_prompt(Draft),
        ),
        (
            "v111-paste-30lines",
            include_str!("../../fixtures/v111-paste-30lines.txt"),
            no_prompt(Draft),
        ),
        (
            "v80-bang-mode",
            include_str!("../../fixtures/v80-bang-mode.txt"),
            no_prompt(Ready),
        ),
        (
            "v11-turn1-end",
            include_str!("../../fixtures/v11-turn1-end.txt"),
            no_prompt(Ready),
        ),
        (
            "c130-ask-esc",
            include_str!("../../fixtures/c130-ask-esc.txt"),
            no_prompt(Ready),
        ),
        (
            "v26-deny",
            include_str!("../../fixtures/v26-deny.txt"),
            no_prompt(Ready),
        ),
        (
            "v31-ask-q1",
            include_str!("../../fixtures/v31-ask-q1.txt"),
            question(Q1_SUBJECT, &Q1_OPTIONS, Some(1), None, &Q1_TABS),
        ),
        (
            "c31-ask-q1",
            include_str!("../../fixtures/c31-ask-q1.txt"),
            question(Q1_SUBJECT, &Q1_OPTIONS, Some(1), None, &Q1_TABS),
        ),
        (
            "v32-ask-q2",
            include_str!("../../fixtures/v32-ask-q2.txt"),
            question(
                Q2_SUBJECT,
                &Q2_OPTIONS,
                Some(1),
                Some(&[]),
                &[
                    ("Next fn", true, false),
                    ("Tests", false, true),
                    ("Style", false, false),
                ],
            ),
        ),
        (
            "v33-ask-q2-toggled",
            include_str!("../../fixtures/v33-ask-q2-toggled.txt"),
            question(
                Q2_SUBJECT,
                &Q2_OPTIONS,
                Some(1),
                Some(&[1, 3]),
                &Q2_TICKED_TABS,
            ),
        ),
        (
            "v34-ask-other",
            include_str!("../../fixtures/v34-ask-other.txt"),
            question(
                Q2_SUBJECT,
                &Q2_OPTIONS,
                Some(1),
                Some(&[1, 3, 5]),
                &Q2_TICKED_TABS,
            ),
        ),
        (
            "v36-ask-other-cursor",
            include_str!("../../fixtures/v36-ask-other-cursor.txt"),
            question(
                Q2_SUBJECT,
                &Q2_OPTIONS,
                Some(5),
                Some(&[1, 3, 5]),
                &Q2_TICKED_TABS,
            ),
        ),
        (
            "v37-ask-other-typed2",
            include_str!("../../fixtures/v37-ask-other-typed2.txt"),
            question(
                Q2_SUBJECT,
                &q2_typed,
                Some(5),
                Some(&[1, 3, 5]),
                &Q2_TICKED_TABS,
            ),
        ),
        (
            "v38-ask-q3",
            include_str!("../../fixtures/v38-ask-q3.txt"),
            question(
                Q2_SUBJECT,
                &q2_typed,
                None,
                Some(&[1, 3, 5]),
                &Q2_TICKED_TABS,
            ),
        ),
        (
            "v39-ask-q3",
            include_str!("../../fixtures/v39-ask-q3.txt"),
            previewed(
                "Which code style should the functions use?",
                &STYLE_OPTIONS,
                1,
                &STYLE_TABS,
                "def add(a: float, b: float) -> float:\n    return a + b",
            ),
        ),
        (
            "v40-ask-q3-down",
            include_str!("../../fixtures/v40-ask-q3-down.txt"),
            previewed(
                "Which code style should the functions use?",
                &STYLE_OPTIONS,
                2,
                &STYLE_TABS,
                "def add(a, b):\n    return a + b",
            ),
        ),
        (
            "v41-ask-notes",
            include_str!("../../fixtures/v41-ask-notes.txt"),
            no_prompt(ComposerState::Dialog),
        ),
        (
            "v2319-ask-preview-w120",
            include_str!("../../fixtures/v2319-ask-preview-w120.txt"),
            previewed(
                PREVIEW_W120_QUESTION,
                &[
                    (1, "An option label of some length 1"),
                    (2, "An option label of some length 2"),
                    (3, "An option label of some length 3"),
                ],
                1,
                &[("Shape", false, true)],
                "fn shape() {\n    let a = 1;\n    let b = 2;\n    a + b\n}",
            ),
        ),
        (
            "claude--v2330-ask-preview3-first",
            include_str!("../../fixtures/claude--v2330-ask-preview3-first.txt"),
            previewed(
                "Which layout?",
                &LAYOUT3_OPTIONS,
                1,
                &[("Layout", false, true)],
                GRID_PREVIEW,
            ),
        ),
        (
            "claude--v2330-ask-preview3-digit-2",
            include_str!("../../fixtures/claude--v2330-ask-preview3-digit-2.txt"),
            previewed(
                "Which layout?",
                &LAYOUT3_OPTIONS,
                2,
                &[("Layout", false, true)],
                LIST_PREVIEW,
            ),
        ),
        (
            "claude--v2330-ask-preview-multi-q1",
            include_str!("../../fixtures/claude--v2330-ask-preview-multi-q1.txt"),
            previewed(
                "Which layout?",
                &LAYOUT_OPTIONS,
                1,
                &[("Layout", false, true), ("Theme", false, false)],
                GRID_PREVIEW,
            ),
        ),
        (
            "claude--v2330-ask-preview-multi-q2",
            include_str!("../../fixtures/claude--v2330-ask-preview-multi-q2.txt"),
            previewed(
                "Which theme?",
                &[(1, "Light"), (2, "Dark")],
                1,
                &[("Layout", true, false), ("Theme", false, true)],
                "+--------+\n| light  |\n| #fff   |\n| bg     |\n+--------+",
            ),
        ),
        (
            "claude--v2330-ask-preview-multi-review",
            include_str!("../../fixtures/claude--v2330-ask-preview-multi-review.txt"),
            Expected {
                tabs: vec![("Layout", true, false), ("Theme", true, false)],
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2330-ask-preview-first",
            include_str!("../../fixtures/claude--v2330-ask-preview-first.txt"),
            previewed(
                "Which layout?",
                &LAYOUT_OPTIONS,
                1,
                &[("Layout", false, true)],
                "+-----+ +-----+ +-----+\n| [] | | [] | | [] |\n+-----+ +-----+ +-----+\n\
                     +-----+ +-----+ +-----+\n| [] | | [] | | [] |\n+-----+ +-----+ +-----+",
            ),
        ),
        (
            "claude--v2330-ask-preview-down",
            include_str!("../../fixtures/claude--v2330-ask-preview-down.txt"),
            previewed(
                "Which layout?",
                &LAYOUT_OPTIONS,
                2,
                &[("Layout", false, true)],
                "+------------------------+\n| [] Item one            |\n| [] Item two            |\n\
                     | [] Item three          |\n+------------------------+",
            ),
        ),
        (
            "claude--v2339-ask-solo",
            include_str!("../../fixtures/claude--v2339-ask-solo.txt"),
            question(
                V2339_SOLO,
                &[(1, "OptA"), (2, "OptB"), (3, "OptC"), (4, "Type something")],
                Some(1),
                None,
                &[("Solo", false, true)],
            ),
        ),
        (
            "claude--v2339-ask-solo-down",
            include_str!("../../fixtures/claude--v2339-ask-solo-down.txt"),
            question(
                V2339_TYPED,
                &[(1, "OptA"), (2, "OptB"), (3, "OptC"), (4, "Type something")],
                Some(2),
                None,
                &[("Typed", false, true)],
            ),
        ),
        (
            "claude--v2339-ask-solo-type-cursor",
            include_str!("../../fixtures/claude--v2339-ask-solo-type-cursor.txt"),
            question(
                V2339_TYPED,
                &[(1, "OptA"), (2, "OptB"), (3, "OptC"), (4, "Type something")],
                Some(4),
                None,
                &[("Typed", false, true)],
            ),
        ),
        (
            "claude--v2339-ask-solo-typed",
            include_str!("../../fixtures/claude--v2339-ask-solo-typed.txt"),
            question(
                V2339_TYPED,
                &[(1, "OptA"), (2, "OptB"), (3, "OptC"), (4, "hello")],
                Some(4),
                None,
                &[("Typed", false, true)],
            ),
        ),
        (
            "claude--v2339-ask-multi-q1",
            include_str!("../../fixtures/claude--v2339-ask-multi-q1.txt"),
            question(
                "Scenario B q1 (driven by keys).",
                &[(1, "X"), (2, "Y"), (3, "Type something")],
                Some(1),
                None,
                &[("First", false, true), ("Second", false, false)],
            ),
        ),
        (
            "claude--v2339-ask-multi-q2-first",
            include_str!("../../fixtures/claude--v2339-ask-multi-q2-first.txt"),
            question(
                V2339_MULTI,
                &[(1, "P"), (2, "Q"), (3, "R"), (4, "Type something")],
                Some(1),
                Some(&[]),
                &[("First", true, false), ("Second", false, true)],
            ),
        ),
        (
            "claude--v2339-ask-multi-q2-ticked",
            include_str!("../../fixtures/claude--v2339-ask-multi-q2-ticked.txt"),
            question(
                V2339_MULTI,
                &[(1, "P"), (2, "Q"), (3, "R"), (4, "Type something")],
                Some(1),
                Some(&[1, 2]),
                &[("First", true, false), ("Second", true, false)],
            ),
        ),
        (
            "claude--v2339-ask-multi-q2-type-cursor",
            include_str!("../../fixtures/claude--v2339-ask-multi-q2-type-cursor.txt"),
            question(
                V2339_MULTI,
                &[(1, "P"), (2, "Q"), (3, "R"), (4, "Type something")],
                Some(4),
                Some(&[1, 2]),
                &[("First", true, false), ("Second", true, false)],
            ),
        ),
        (
            "claude--v2339-ask-multi-q2-next",
            include_str!("../../fixtures/claude--v2339-ask-multi-q2-next.txt"),
            question(
                V2339_MULTI,
                &[(1, "P"), (2, "Q"), (3, "R"), (4, "Type something")],
                None,
                Some(&[1, 2]),
                &[("First", true, false), ("Second", true, false)],
            ),
        ),
        (
            "claude--v2339-ask-multi-q2-typed-next",
            include_str!("../../fixtures/claude--v2339-ask-multi-q2-typed-next.txt"),
            question(
                "Second capture step (multi-select): pick one or more.",
                &[(1, "Red"), (2, "Green"), (3, "Blue"), (4, "manually typed")],
                None,
                Some(&[1, 3, 4]),
                &[("Capture 1", true, false), ("Capture 2", true, false)],
            ),
        ),
        (
            "claude--v2339-ask-review",
            include_str!("../../fixtures/claude--v2339-ask-review.txt"),
            Expected {
                tabs: vec![("First", true, false), ("Second", true, false)],
                body: Some("First -> X\nSecond -> Q, P"),
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2339-ask-long-question",
            include_str!("../../fixtures/claude--v2339-ask-long-question.txt"),
            question(
                V2339_LONG,
                &[(1, "Alpha"), (2, "Beta"), (3, "Type something")],
                Some(1),
                None,
                &[("Capture 1", false, true), ("Capture 2", false, false)],
            ),
        ),
        (
            "claude--v2346-ask-solo",
            include_str!("../../fixtures/claude--v2346-ask-solo.txt"),
            question(
                "Which fruit?",
                &[(1, "Apple"), (2, "Pear"), (3, "Type something")],
                Some(1),
                None,
                &[("Fruit", false, true)],
            ),
        ),
        (
            "claude--v2346-ask-multi-q1",
            include_str!("../../fixtures/claude--v2346-ask-multi-q1.txt"),
            question(
                "Which color?",
                &[(1, "Red"), (2, "Blue"), (3, "Type something")],
                Some(1),
                None,
                &[("Color", false, true), ("Size", false, false)],
            ),
        ),
        (
            "claude--v2346-ask-multi-q2",
            include_str!("../../fixtures/claude--v2346-ask-multi-q2.txt"),
            question(
                "Which sizes?",
                &[(1, "Small"), (2, "Large"), (3, "Type something")],
                Some(1),
                Some(&[]),
                &[("Color", true, false), ("Size", false, true)],
            ),
        ),
        (
            "claude--v2346-ask-multi-q2-ticked",
            include_str!("../../fixtures/claude--v2346-ask-multi-q2-ticked.txt"),
            question(
                "Which sizes?",
                &[(1, "Small"), (2, "Large"), (3, "Type something")],
                Some(1),
                Some(&[1]),
                &[("Color", true, false), ("Size", true, false)],
            ),
        ),
        (
            "claude--v2346-ask-review",
            include_str!("../../fixtures/claude--v2346-ask-review.txt"),
            Expected {
                tabs: vec![("Color", true, false), ("Size", true, false)],
                body: Some("Color -> Red\nSize -> Small"),
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2346-permission",
            include_str!("../../fixtures/claude--v2346-permission.txt"),
            Expected {
                body: Some("New-Item -ItemType File probe-perm.txt"),
                ..permission(
                    "Create probe-perm.txt",
                    &[
                        (1, "Yes"),
                        (2, "Yes, and don\u{2019}t ask again for: New-Item *"),
                        (
                            3,
                            "Yes, and switch to auto mode · auto mode handles these prompts for you",
                        ),
                        (4, "No"),
                    ],
                    Some("New-Item *"),
                )
            },
        ),
        (
            "claude--v2346-trust",
            include_str!("../../fixtures/claude--v2346-trust.txt"),
            dialog(
                Trust,
                "C:\\dev\\probe-repo",
                &[(1, "No, exit"), (2, "Yes, I trust this folder")],
                Some(1),
            ),
        ),
        (
            "claude--v2346-mcp-server",
            include_str!("../../fixtures/claude--v2346-mcp-server.txt"),
            Expected {
                body: Some(
                    "MCP servers may execute code or access system resources. All tool \
                         calls require approval. Learn more in the MCP\ndocumentation.",
                ),
                ..dialog(
                    McpServer,
                    "probe",
                    &[
                        (1, "Use this MCP server"),
                        (2, "Use this and all future MCP servers in this project"),
                        (3, "Continue without using this MCP server"),
                    ],
                    Some(3),
                )
            },
        ),
        (
            "claude--v2346-rewind",
            include_str!("../../fixtures/claude--v2346-rewind.txt"),
            Expected {
                body: Some(rewind_body),
                ..closable_with(
                    "rewind",
                    "Rewind",
                    &[
                        (1, "Reply with just the word hi."),
                        (2, "(current)"),
                        (3, "Close"),
                    ],
                    Some(2),
                )
            },
        ),
        (
            "claude--v2346-rewind-restore",
            include_str!("../../fixtures/claude--v2346-rewind-restore.txt"),
            closable_with(
                "rewind_restore",
                "Rewind",
                &[
                    (1, "Restore conversation"),
                    (2, "Summarize from here"),
                    (3, "Summarize up to here"),
                    (4, "Never mind"),
                    (5, "Close"),
                ],
                Some(1),
            ),
        ),
        (
            "claude--v2346-btw-pending",
            include_str!("../../fixtures/claude--v2346-btw-pending.txt"),
            Expected {
                body: Some("what is two plus two? answer in one word"),
                ..closable("btw_pending", "Side question")
            },
        ),
        (
            "claude--v2346-btw",
            include_str!("../../fixtures/claude--v2346-btw.txt"),
            Expected {
                body: Some("what is two plus two? answer in one word\n\nFour"),
                ..closable("btw", "Side question")
            },
        ),
        (
            "claude--v2346-plan",
            include_str!("../../fixtures/claude--v2346-plan.txt"),
            dialog(
                Plan,
                "Create C:\\dev\\probe-repo\\hello.txt",
                &[
                    (1, "Yes, and use auto mode"),
                    (2, "Yes, manually approve edits"),
                    (3, "Tell Claude what to change"),
                ],
                Some(1),
            ),
        ),
        (
            "claude--v2346-transcript",
            include_str!("../../fixtures/claude--v2346-transcript.txt"),
            closable("transcript", "Transcript"),
        ),
        (
            "claude--v2358-ask-three-q1-w50",
            include_str!("../../fixtures/claude--v2358-ask-three-q1-w50.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build", false, true),
                    ("Test tier", false, false),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q1-w59",
            include_str!("../../fixtures/claude--v2358-ask-three-q1-w59.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build", false, true),
                    ("Test tier", false, false),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q1-w90",
            include_str!("../../fixtures/claude--v2358-ask-three-q1-w90.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build", false, true),
                    ("Test tier", false, false),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q2-after-answer-w45",
            include_str!("../../fixtures/claude--v2358-ask-three-q2-after-answer-w45.txt"),
            question(
                "Which test tier should follow?",
                &[
                    (1, "Unit"),
                    (2, "Smoke"),
                    (3, "Live"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build", true, false),
                    ("Test tier", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q2-after-answer-w59",
            include_str!("../../fixtures/claude--v2358-ask-three-q2-after-answer-w59.txt"),
            question(
                "Which test tier should follow?",
                &[
                    (1, "Unit"),
                    (2, "Smoke"),
                    (3, "Live"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build", true, false),
                    ("Test tier", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q2-after-answer-w90",
            include_str!("../../fixtures/claude--v2358-ask-three-q2-after-answer-w90.txt"),
            question(
                "Which test tier should follow?",
                &[
                    (1, "Unit"),
                    (2, "Smoke"),
                    (3, "Live"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build", true, false),
                    ("Test tier", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q2-type-empty-w59",
            include_str!("../../fixtures/claude--v2358-ask-three-q2-type-empty-w59.txt"),
            question(
                "Which test tier should follow?",
                &[
                    (1, "Unit"),
                    (2, "Smoke"),
                    (3, "Live"),
                    (4, "Type something"),
                ],
                Some(4),
                None,
                &[
                    ("Build", true, false),
                    ("Test tier", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q2-type-empty-w90",
            include_str!("../../fixtures/claude--v2358-ask-three-q2-type-empty-w90.txt"),
            question(
                "Which test tier should follow?",
                &[
                    (1, "Unit"),
                    (2, "Smoke"),
                    (3, "Live"),
                    (4, "Type something"),
                ],
                Some(4),
                None,
                &[
                    ("Build", true, false),
                    ("Test tier", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q2-type-text-w45",
            include_str!("../../fixtures/claude--v2358-ask-three-q2-type-text-w45.txt"),
            question(
                "Which test tier should follow?",
                &[(1, "Unit"), (2, "Smoke"), (3, "Live"), (4, "my own answer")],
                Some(4),
                None,
                &[
                    ("Build", true, false),
                    ("Test tier", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q2-type-text-w59",
            include_str!("../../fixtures/claude--v2358-ask-three-q2-type-text-w59.txt"),
            question(
                "Which test tier should follow?",
                &[(1, "Unit"), (2, "Smoke"), (3, "Live"), (4, "my own answer")],
                Some(4),
                None,
                &[
                    ("Build", true, false),
                    ("Test tier", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-q2-type-text-w90",
            include_str!("../../fixtures/claude--v2358-ask-three-q2-type-text-w90.txt"),
            question(
                "Which test tier should follow?",
                &[(1, "Unit"), (2, "Smoke"), (3, "Live"), (4, "my own answer")],
                Some(4),
                None,
                &[
                    ("Build", true, false),
                    ("Test tier", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-three-review-w50",
            include_str!("../../fixtures/claude--v2358-ask-three-review-w50.txt"),
            Expected {
                tabs: vec![
                    ("Build", true, false),
                    ("Test tier", true, false),
                    ("Report", true, false),
                ],
                body: Some("Build -> Debug\nTest tier -> my own answer\nReport -> Chat"),
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2358-ask-three-review-w59",
            include_str!("../../fixtures/claude--v2358-ask-three-review-w59.txt"),
            Expected {
                tabs: vec![
                    ("Build", true, false),
                    ("Test tier", true, false),
                    ("Report", true, false),
                ],
                body: Some("Build -> Debug\nTest tier -> my own answer\nReport -> Chat"),
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2358-ask-three-review-w90",
            include_str!("../../fixtures/claude--v2358-ask-three-review-w90.txt"),
            Expected {
                tabs: vec![
                    ("Build", true, false),
                    ("Test tier", true, false),
                    ("Report", true, false),
                ],
                body: Some("Build -> Debug\nTest tier -> my own answer\nReport -> Chat"),
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2358-ask-single-w50",
            include_str!("../../fixtures/claude--v2358-ask-single-w50.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[("Build", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-single-w90",
            include_str!("../../fixtures/claude--v2358-ask-single-w90.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[("Build", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-single-type-text-w59",
            include_str!("../../fixtures/claude--v2358-ask-single-type-text-w59.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "my own answer"),
                ],
                Some(4),
                None,
                &[("Build", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-single-type-text-w90",
            include_str!("../../fixtures/claude--v2358-ask-single-type-text-w90.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "my own answer"),
                ],
                Some(4),
                None,
                &[("Build", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-multi-w50",
            include_str!("../../fixtures/claude--v2358-ask-multi-w50.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "Type something"),
                ],
                Some(1),
                Some(&[]),
                &[("Checks", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-multi-w90",
            include_str!("../../fixtures/claude--v2358-ask-multi-w90.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "Type something"),
                ],
                Some(1),
                Some(&[]),
                &[("Checks", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-multi-type-text-w59",
            include_str!("../../fixtures/claude--v2358-ask-multi-type-text-w59.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "my own answer"),
                ],
                Some(4),
                Some(&[1, 4]),
                &[("Checks", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-multi-type-text-w90",
            include_str!("../../fixtures/claude--v2358-ask-multi-type-text-w90.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "my own answer"),
                ],
                Some(4),
                Some(&[1, 4]),
                &[("Checks", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-multi-on-submit-w50",
            include_str!("../../fixtures/claude--v2358-ask-multi-on-submit-w50.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "my own answer"),
                ],
                None,
                Some(&[1, 4]),
                &[("Checks", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-multi-on-submit-w90",
            include_str!("../../fixtures/claude--v2358-ask-multi-on-submit-w90.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "my own answer"),
                ],
                None,
                Some(&[1, 4]),
                &[("Checks", false, true)],
            ),
        ),
        (
            "claude--v2358-ask-mixed-q2-multi-w50",
            include_str!("../../fixtures/claude--v2358-ask-mixed-q2-multi-w50.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "Type something"),
                ],
                Some(1),
                Some(&[]),
                &[
                    ("Build", true, false),
                    ("Checks", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-mixed-q2-multi-w59",
            include_str!("../../fixtures/claude--v2358-ask-mixed-q2-multi-w59.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "Type something"),
                ],
                Some(1),
                Some(&[]),
                &[
                    ("Build", true, false),
                    ("Checks", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-mixed-q2-multi-w90",
            include_str!("../../fixtures/claude--v2358-ask-mixed-q2-multi-w90.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "Type something"),
                ],
                Some(1),
                Some(&[]),
                &[
                    ("Build", true, false),
                    ("Checks", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-mixed-q2-multi-on-next-w50",
            include_str!("../../fixtures/claude--v2358-ask-mixed-q2-multi-on-next-w50.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "my own answer"),
                ],
                None,
                Some(&[4]),
                &[
                    ("Build", true, false),
                    ("Checks", true, false),
                    ("Report", false, true),
                ],
            ),
        ),
        (
            "claude--v2358-ask-mixed-q2-multi-on-next-w90",
            include_str!("../../fixtures/claude--v2358-ask-mixed-q2-multi-on-next-w90.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "my own answer"),
                ],
                None,
                Some(&[4]),
                &[
                    ("Build", true, false),
                    ("Checks", true, false),
                    ("Report", false, true),
                ],
            ),
        ),
        (
            "claude--v2358-ask-four-q1-w50",
            include_str!("../../fixtures/claude--v2358-ask-four-q1-w50.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build target", false, true),
                    ("Test tier no", false, false),
                    ("Report place", false, false),
                    ("Who is told?", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-four-q1-w59",
            include_str!("../../fixtures/claude--v2358-ask-four-q1-w59.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build target", false, true),
                    ("Test tier no", false, false),
                    ("Report place", false, false),
                    ("Who is told?", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-four-q3-after-two-w50",
            include_str!("../../fixtures/claude--v2358-ask-four-q3-after-two-w50.txt"),
            question(
                "Where should the result go?",
                &[
                    (1, "Chat"),
                    (2, "File"),
                    (3, "Email"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build target", true, false),
                    ("Test tier no", true, false),
                    ("Report place", false, true),
                    ("Who is told?", false, false),
                ],
            ),
        ),
        (
            "claude--v2358-ask-four-q3-after-two-w59",
            include_str!("../../fixtures/claude--v2358-ask-four-q3-after-two-w59.txt"),
            question(
                "Where should the result go?",
                &[
                    (1, "Chat"),
                    (2, "File"),
                    (3, "Email"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build target", true, false),
                    ("Test tier no", true, false),
                    ("Report place", false, true),
                    ("Who is told?", false, false),
                ],
            ),
        ),
        (
            "c2.1.358-ask-three-q1-w59",
            include_str!("../../fixtures/c2.1.358-ask-three-q1-w59.txt"),
            question(
                "Which build should run first?",
                &[
                    (1, "Debug"),
                    (2, "Release"),
                    (3, "Nightly"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build", false, true),
                    ("Test tier", false, false),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "c2.1.358-ask-three-review-w50",
            include_str!("../../fixtures/c2.1.358-ask-three-review-w50.txt"),
            Expected {
                tabs: vec![
                    ("Build", true, false),
                    ("Test tier", true, false),
                    ("Report", true, false),
                ],
                body: Some("Build -> Debug\nTest tier -> my own answer\nReport -> Chat"),
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "c2.1.358-ask-mixed-q2-multi-w59",
            include_str!("../../fixtures/c2.1.358-ask-mixed-q2-multi-w59.txt"),
            question(
                "Which checks should run?",
                &[
                    (1, "Clippy"),
                    (2, "Format"),
                    (3, "Tests"),
                    (4, "Type something"),
                ],
                Some(1),
                Some(&[]),
                &[
                    ("Build", true, false),
                    ("Checks", false, true),
                    ("Report", false, false),
                ],
            ),
        ),
        (
            "c2.1.358-ask-four-q3-after-two-w59",
            include_str!("../../fixtures/c2.1.358-ask-four-q3-after-two-w59.txt"),
            question(
                "Where should the result go?",
                &[
                    (1, "Chat"),
                    (2, "File"),
                    (3, "Email"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[
                    ("Build target", true, false),
                    ("Test tier no", true, false),
                    ("Report place", false, true),
                    ("Who is told?", false, false),
                ],
            ),
        ),
        (
            "v42-ask-review",
            include_str!("../../fixtures/v42-ask-review.txt"),
            Expected {
                tabs: vec![
                    ("Next fn", true, false),
                    ("Tests", true, false),
                    ("Style", true, false),
                ],
                body: Some(REVIEW_BODY),
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "v42-ask-review-w40-bar-wrapped",
            include_str!("../../fixtures/v42-ask-review-w40-bar-wrapped--synthesized.txt"),
            Expected {
                tabs: Vec::new(),
                body: Some(REVIEW_BODY),
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "v42-ask-review-w40-bar-scrolled",
            include_str!("../../fixtures/v42-ask-review-w40-bar-scrolled--synthesized.txt"),
            Expected {
                tabs: Vec::new(),
                body: Some(REVIEW_BODY),
                ..dialog(
                    Review,
                    "Review your answers",
                    &[(1, "Submit answers"), (2, "Cancel")],
                    Some(1),
                )
            },
        ),
        (
            "claude--v2330-ask-review-w54",
            include_str!("../../fixtures/claude--v2330-ask-review-w54.txt"),
            v2330(
                vec![("Colour", true, false), ("Number", true, false)],
                V2330_REVIEW_BODY,
            ),
        ),
        (
            "claude--v2330-ask-review-w120",
            include_str!("../../fixtures/claude--v2330-ask-review-w120.txt"),
            v2330(
                vec![("Fruit", true, false), ("Day", true, false)],
                V2330_WIDE_REVIEW_BODY,
            ),
        ),
        (
            "claude--v2330-ask-review-gutter-w54--synthesized",
            include_str!("../../fixtures/claude--v2330-ask-review-gutter-w54--synthesized.txt"),
            v2330(
                vec![("Audio", true, false), ("Palette", true, false)],
                V2330_GUTTER_REVIEW_BODY,
            ),
        ),
        (
            "claude--v2330-review-quoted-with-bar--synthesized",
            include_str!("../../fixtures/claude--v2330-review-quoted-with-bar--synthesized.txt"),
            no_prompt(Ready),
        ),
        (
            "claude--v2330-review-under-quoted-ready--synthesized",
            include_str!("../../fixtures/claude--v2330-review-under-quoted-ready--synthesized.txt"),
            v2330(Vec::new(), V2330_WIDE_REVIEW_BODY),
        ),
        (
            "v167-agent-view-ask",
            include_str!("../../fixtures/v167-agent-view-ask.txt"),
            question(
                "Pick a colour",
                &COLOUR_OPTIONS,
                Some(1),
                None,
                &COLOUR_TABS,
            ),
        ),
        (
            "v172-agent-view-ask-down",
            include_str!("../../fixtures/v172-agent-view-ask-down.txt"),
            question(
                "Pick a size",
                &[(1, "Small"), (2, "Large"), (3, "Type something")],
                Some(2),
                None,
                &[("Size", false, true)],
            ),
        ),
        (
            "v192-agent-view-ask-with-chat-about-this",
            include_str!("../../fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
            question(
                "Pick a colour",
                &COLOUR_OPTIONS,
                Some(1),
                None,
                &COLOUR_TABS,
            ),
        ),
        (
            "v2319-ask-long-question-w120",
            include_str!("../../fixtures/v2319-ask-long-question-w120.txt"),
            question(
                LONG_QUESTION,
                &[
                    (1, "vNext (Recommended)"),
                    (2, "vNext+1"),
                    (3, "Backlog"),
                    (4, "Type something"),
                ],
                Some(1),
                None,
                &[("RT-1245", false, true)],
            ),
        ),
        (
            "claude--v2330-file-panel-ask-w147x82",
            include_str!("../../fixtures/claude--v2330-file-panel-ask-w147x82.txt"),
            question(
                "Keep the file?",
                &[(1, "Yes"), (2, "No"), (3, "Type something")],
                Some(1),
                None,
                &[("Keep", false, true)],
            ),
        ),
        (
            "v168-agent-view-left-background",
            include_str!("../../fixtures/v168-agent-view-left-background.txt"),
            overlay("background"),
        ),
        (
            "v43-ask-submitted",
            include_str!("../../fixtures/v43-ask-submitted.txt"),
            no_prompt(Ready),
        ),
        (
            "c32-ask-chat",
            include_str!("../../fixtures/c32-ask-chat.txt"),
            no_prompt(Working),
        ),
    ];
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(name, text, expected)| {
            mismatch(&read_capture(text), expected).map(|why| format!("{name}: {why}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "captures read the wrong dialog:\n{}",
        wrong.join("\n")
    );
}
