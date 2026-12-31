//! The recipe test that every answer produces the expected keys and readings.

use agent_api::{AnswerRecipe, AnswerRefusal, Key, ScreenExpect};
use protocol::ChatAnswerKind;

use super::support::{Steps, option, prompt_of, text, toggle};
use crate::screen::dialogs::recipe_for;

fn steps(recipe: AnswerRecipe) -> Steps {
    recipe
        .steps
        .into_iter()
        .map(|step| (step.keys, step.expect))
        .collect()
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one row per answer; the table is the test"
)]
fn recipes_per_answer() {
    use ScreenExpect::{
        Any, DialogGone, FieldReads, NoticeAnswered, OptionSelected, OptionTicked, OptionsShown,
        SameDialog, SameDialogMayStay,
    };
    let v31 = include_str!("../../fixtures/v31-ask-q1.txt");
    let preview3 = include_str!("../../fixtures/claude--v2330-ask-preview3-first.txt");
    let preview_multi = include_str!("../../fixtures/claude--v2330-ask-preview-multi-q1.txt");
    let rewind_picker_code = include_str!("../../fixtures/claude--v2330-rewind-picker-code.txt");
    let rewind_confirm_code = include_str!("../../fixtures/claude--v2330-rewind-confirm-code.txt");
    let v95_rewind = include_str!("../../fixtures/v95-rewind.txt");
    let v32 = include_str!("../../fixtures/v32-ask-q2.txt");
    let v33 = include_str!("../../fixtures/v33-ask-q2-toggled.txt");
    let v36 = include_str!("../../fixtures/v36-ask-other-cursor.txt");
    let v37 = include_str!("../../fixtures/v37-ask-other-typed2.txt");
    let v38 = include_str!("../../fixtures/v38-ask-q3.txt");
    let v42 = include_str!("../../fixtures/v42-ask-review.txt");
    let v42_scrolled =
        include_str!("../../fixtures/v42-ask-review-w40-bar-scrolled--synthesized.txt");
    let c23 = include_str!("../../fixtures/c23-perm-bash.txt");
    let v21 = include_str!("../../fixtures/v21-perm-bash.txt");
    let v51 = include_str!("../../fixtures/v51-plan-dialog.txt");
    let v01 = include_str!("../../fixtures/v01-start.txt");
    let collie_trust = include_str!("../../fixtures/claude--trust-prompt.txt");
    let mcp_server = include_str!("../../fixtures/claude--mcp-server-prompt.txt");
    let auto_mode = include_str!("../../fixtures/v330-auto-mode.txt");
    let auto_mode_down = include_str!("../../fixtures/v330-auto-mode-down.txt");
    let servers = include_str!("../../fixtures/v330-mcp-servers.txt");
    let servers_down = include_str!("../../fixtures/v330-mcp-servers-down.txt");
    let servers_w60 = include_str!("../../fixtures/v330-mcp-servers-w60.txt");
    let servers_on_enable = include_str!("../../fixtures/v330-mcp-servers-on-enable.txt");
    // A server toggled: the arrows to its row, when it is not the cursor's, then Space.
    let space =
        |number: u32, ticked: bool| (vec![Key::Text(text(" "))], OptionTicked(number, ticked));
    let enter_gone = || (vec![Key::Enter], DialogGone);
    let v152 = include_str!("../../fixtures/v152-learn-more.txt");
    let v152_collapsed = include_str!("../../fixtures/v152-heads-up-collapsed.txt");
    let offer_clipped =
        include_str!("../../fixtures/claude--v2330-heads-up-offer-60x20-clipped.txt");
    let offer_revealed =
        include_str!("../../fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt");
    let v23 = include_str!("../../fixtures/v23-amend-open.txt");
    let v52 = include_str!("../../fixtures/v52-plan-feedback-open.txt");
    let v53 = include_str!("../../fixtures/v53-plan-feedback-typed.txt");
    let typed = |value: &str| {
        Ok(vec![
            (vec![Key::Text(text(value))], SameDialog),
            (vec![Key::Enter], Any),
        ])
    };
    let refused = Err(AnswerRefusal::NotThisDialog);
    let type_x = || ChatAnswerKind::TypeSomething { text: text("x") };
    let digit = |n: u8| (vec![Key::Digit(n)], DialogGone);
    let transcript = include_str!("../../fixtures/claude--v2330-transcript-overlay.txt");
    let cases: Vec<(&str, &str, ChatAnswerKind, Result<Steps, AnswerRefusal>)> = vec![
        (
            "claude--v2330-transcript-overlay",
            transcript,
            option(1),
            Ok(vec![(vec![Key::Text(text("q"))], DialogGone)]),
        ),
        ("c23-perm-bash", c23, option(1), Ok(vec![digit(1)])),
        ("c23-perm-bash", c23, option(2), Ok(vec![digit(2)])),
        ("c23-perm-bash", c23, option(4), Ok(vec![digit(4)])),
        (
            "c23-perm-bash",
            c23,
            ChatAnswerKind::AllowWithText {
                text: text("but print 6*8 instead"),
            },
            Ok(vec![
                (vec![Key::Tab], SameDialog),
                (vec![Key::Text(text("but print 6*8 instead"))], SameDialog),
                (vec![Key::Enter], DialogGone),
            ]),
        ),
        (
            "c23-perm-bash",
            c23,
            ChatAnswerKind::DenyWithText {
                text: text("use 6*8"),
            },
            Ok(vec![digit(4)]),
        ),
        ("v21-perm-bash", v21, option(1), Ok(vec![digit(1)])),
        ("v21-perm-bash", v21, option(3), Ok(vec![digit(3)])),
        ("v51-plan-dialog", v51, option(1), Ok(vec![digit(1)])),
        ("v51-plan-dialog", v51, option(2), Ok(vec![digit(2)])),
        (
            "v51-plan-dialog",
            v51,
            ChatAnswerKind::TypeSomething {
                text: text("also test div(6, 3) == 2"),
            },
            Ok(vec![
                (vec![Key::Digit(3)], SameDialog),
                (
                    vec![Key::Text(text("also test div(6, 3) == 2"))],
                    SameDialog,
                ),
                (vec![Key::Enter], Any),
            ]),
        ),
        (
            "v01-start",
            v01,
            option(2),
            Ok(vec![
                (vec![Key::Down], OptionSelected(2)),
                (vec![Key::Enter], DialogGone),
            ]),
        ),
        (
            "v01-start",
            v01,
            option(1),
            Ok(vec![(vec![Key::Enter], DialogGone)]),
        ),
        (
            "claude--trust-prompt",
            collie_trust,
            option(1),
            Ok(vec![(vec![Key::Enter], DialogGone)]),
        ),
        (
            "claude--trust-prompt",
            collie_trust,
            option(2),
            Ok(vec![
                (vec![Key::Down], OptionSelected(2)),
                (vec![Key::Enter], DialogGone),
            ]),
        ),
        (
            "claude--mcp-server-prompt",
            mcp_server,
            option(1),
            Ok(vec![
                (vec![Key::Up, Key::Up], OptionSelected(1)),
                (vec![Key::Enter], DialogGone),
            ]),
        ),
        (
            "claude--mcp-server-prompt",
            mcp_server,
            option(3),
            Ok(vec![(vec![Key::Enter], DialogGone)]),
        ),
        (
            "v330-auto-mode",
            auto_mode,
            option(1),
            Ok(vec![enter_gone()]),
        ),
        (
            "v330-auto-mode",
            auto_mode,
            option(2),
            Ok(vec![(vec![Key::Down], OptionSelected(2)), enter_gone()]),
        ),
        (
            "v330-auto-mode-down",
            auto_mode_down,
            option(1),
            Ok(vec![(vec![Key::Up], OptionSelected(1)), enter_gone()]),
        ),
        (
            "v330-auto-mode-down",
            auto_mode_down,
            option(2),
            Ok(vec![enter_gone()]),
        ),
        (
            "v330-mcp-servers",
            servers,
            toggle(1),
            Ok(vec![space(1, false)]),
        ),
        (
            "v330-mcp-servers",
            servers,
            toggle(2),
            Ok(vec![(vec![Key::Down], OptionSelected(2)), space(2, false)]),
        ),
        (
            "v330-mcp-servers",
            servers,
            toggle(3),
            Ok(vec![
                (vec![Key::Down; 2], OptionSelected(3)),
                space(3, false),
            ]),
        ),
        (
            "v330-mcp-servers-down",
            servers_down,
            toggle(1),
            Ok(vec![(vec![Key::Up], OptionSelected(1)), space(1, false)]),
        ),
        (
            "v330-mcp-servers-down",
            servers_down,
            toggle(2),
            Ok(vec![space(2, false)]),
        ),
        (
            "v330-mcp-servers-down",
            servers_down,
            toggle(3),
            Ok(vec![(vec![Key::Down], OptionSelected(3)), space(3, false)]),
        ),
        (
            "v330-mcp-servers-w60",
            servers_w60,
            toggle(1),
            Ok(vec![(vec![Key::Up; 2], OptionSelected(1)), space(1, false)]),
        ),
        (
            "v330-mcp-servers-w60",
            servers_w60,
            toggle(2),
            Ok(vec![(vec![Key::Up], OptionSelected(2)), space(2, true)]),
        ),
        (
            "v330-mcp-servers-w60",
            servers_w60,
            toggle(3),
            Ok(vec![space(3, false)]),
        ),
        (
            "v330-mcp-servers-on-enable",
            servers_on_enable,
            toggle(1),
            Ok(vec![(vec![Key::Up; 3], OptionSelected(1)), space(1, false)]),
        ),
        (
            "v330-mcp-servers-on-enable",
            servers_on_enable,
            toggle(2),
            Ok(vec![(vec![Key::Up; 2], OptionSelected(2)), space(2, true)]),
        ),
        (
            "v330-mcp-servers-on-enable",
            servers_on_enable,
            toggle(3),
            Ok(vec![(vec![Key::Up], OptionSelected(3)), space(3, false)]),
        ),
        (
            "v330-mcp-servers",
            servers,
            ChatAnswerKind::Submit,
            Ok(vec![(vec![Key::Down; 3], OptionSelected(4)), enter_gone()]),
        ),
        (
            "v330-mcp-servers-w60",
            servers_w60,
            ChatAnswerKind::Submit,
            Ok(vec![(vec![Key::Down], OptionSelected(4)), enter_gone()]),
        ),
        (
            "v330-mcp-servers-on-enable",
            servers_on_enable,
            ChatAnswerKind::Submit,
            Ok(vec![enter_gone()]),
        ),
        ("v330-mcp-servers", servers, option(1), refused.clone()),
        (
            "v330-mcp-servers",
            servers,
            toggle(4),
            Err(AnswerRefusal::UnknownOption(4)),
        ),
        (
            "claude--v2330-heads-up-offer-60x20-clipped",
            offer_clipped,
            ChatAnswerKind::Reveal,
            Ok(vec![(vec![Key::CtrlX, Key::Tab], OptionsShown)]),
        ),
        (
            "claude--v2330-heads-up-offer-60x20-clipped",
            offer_clipped,
            option(1),
            Err(AnswerRefusal::UnknownOption(1)),
        ),
        (
            "claude--v2330-heads-up-offer-60x20-after-ctrlx-tab",
            offer_revealed,
            ChatAnswerKind::Reveal,
            refused.clone(),
        ),
        (
            "claude--v2330-heads-up-offer-60x20-after-ctrlx-tab",
            offer_revealed,
            option(1),
            Ok(vec![(vec![Key::Digit(1)], NoticeAnswered)]),
        ),
        (
            "v152-heads-up-collapsed",
            v152_collapsed,
            ChatAnswerKind::Reveal,
            refused.clone(),
        ),
        (
            "v152-learn-more",
            v152,
            option(1),
            Ok(vec![(vec![Key::Digit(1)], NoticeAnswered)]),
        ),
        (
            "v152-learn-more",
            v152,
            option(2),
            Ok(vec![(vec![Key::Digit(2)], NoticeAnswered)]),
        ),
        (
            "v152-learn-more",
            v152,
            option(0),
            Ok(vec![(vec![Key::Digit(0)], NoticeAnswered)]),
        ),
        (
            "c23-perm-bash",
            c23,
            option(9),
            Err(AnswerRefusal::UnknownOption(9)),
        ),
        (
            "c23-perm-bash",
            c23,
            ChatAnswerKind::Toggle { number: 1 },
            Err(AnswerRefusal::NotThisDialog),
        ),
        (
            "v01-start",
            v01,
            ChatAnswerKind::AllowWithText { text: text("ok") },
            Err(AnswerRefusal::NotThisDialog),
        ),
        ("v52-plan-feedback-open", v52, type_x(), typed("x")),
        ("v53-plan-feedback-typed", v53, type_x(), typed("x")),
        ("v52-plan-feedback-open", v52, option(1), refused.clone()),
        ("v23-amend-open", v23, option(1), refused.clone()),
        (
            "v23-amend-open",
            v23,
            ChatAnswerKind::DenyWithText { text: text("x") },
            refused.clone(),
        ),
        (
            "v23-amend-open",
            v23,
            ChatAnswerKind::AllowWithText { text: text("x") },
            refused.clone(),
        ),
        ("v51-plan-dialog", v51, option(3), refused.clone()),
        (
            "v51-plan-dialog",
            v51,
            ChatAnswerKind::TypeSomething { text: text("") },
            Err(AnswerRefusal::TextEmpty),
        ),
        (
            "v31-ask-q1",
            v31,
            option(1),
            Ok(vec![(vec![Key::Digit(1)], Any)]),
        ),
        (
            "v31-ask-q1",
            v31,
            option(3),
            Ok(vec![(vec![Key::Digit(3)], Any)]),
        ),
        (
            "v31-ask-q1",
            v31,
            option(5),
            Err(AnswerRefusal::UnknownOption(5)),
        ),
        (
            "v31-ask-q1",
            v31,
            type_x(),
            Ok(vec![
                (vec![Key::Down; 3], OptionSelected(4)),
                (vec![Key::Text(text("A"))], SameDialogMayStay),
                (vec![Key::Backspace], SameDialogMayStay),
                (vec![Key::Text(text("x"))], FieldReads(4, text("x"))),
                (vec![Key::Enter], Any),
            ]),
        ),
        (
            "v31-ask-q1",
            v31,
            ChatAnswerKind::TypeSomething { text: text("  ") },
            Err(AnswerRefusal::TextEmpty),
        ),
        (
            "v31-ask-q1",
            v31,
            ChatAnswerKind::Back,
            Ok(vec![(vec![Key::Left], Any)]),
        ),
        (
            "v31-ask-q1",
            v31,
            ChatAnswerKind::Skip,
            Ok(vec![(vec![Key::Right], Any)]),
        ),
        ("v31-ask-q1", v31, option(4), refused.clone()),
        ("v31-ask-q1", v31, toggle(1), refused.clone()),
        ("v31-ask-q1", v31, ChatAnswerKind::Submit, refused.clone()),
        // A previews step: a digit only moves the cursor, so the arrows
        // move it to the option and Enter picks it, closing the step.
        (
            "claude--v2330-ask-preview3-first",
            preview3,
            option(1),
            Ok(vec![(vec![Key::Enter], DialogGone)]),
        ),
        (
            "claude--v2330-ask-preview3-first",
            preview3,
            option(3),
            Ok(vec![
                (vec![Key::Down; 2], OptionSelected(3)),
                (vec![Key::Enter], DialogGone),
            ]),
        ),
        (
            "claude--v2330-ask-preview-multi-q1",
            preview_multi,
            option(2),
            Ok(vec![
                (vec![Key::Down], OptionSelected(2)),
                (vec![Key::Enter], DialogGone),
            ]),
        ),
        (
            "claude--v2330-ask-preview3-first",
            preview3,
            toggle(1),
            refused.clone(),
        ),
        (
            "claude--v2330-ask-preview3-first",
            preview3,
            ChatAnswerKind::Submit,
            refused.clone(),
        ),
        (
            "claude--v2330-ask-preview3-first",
            preview3,
            type_x(),
            refused.clone(),
        ),
        (
            "claude--v2330-ask-preview3-first",
            preview3,
            ChatAnswerKind::Back,
            refused.clone(),
        ),
        (
            "claude--v2330-ask-preview3-first",
            preview3,
            ChatAnswerKind::Skip,
            refused.clone(),
        ),
        // A Rewind prompt: the arrows move the cursor to the row and
        // Enter picks it; its Close is the last option, whatever its
        // number, and Esc is its key.
        (
            "claude--v2330-rewind-picker-code",
            rewind_picker_code,
            option(1),
            Ok(vec![
                (vec![Key::Up; 2], OptionSelected(1)),
                (vec![Key::Enter], Any),
            ]),
        ),
        (
            "claude--v2330-rewind-picker-code",
            rewind_picker_code,
            option(3),
            Ok(vec![(vec![Key::Enter], Any)]),
        ),
        (
            "claude--v2330-rewind-picker-code",
            rewind_picker_code,
            option(4),
            Ok(vec![(vec![Key::Esc], Any)]),
        ),
        (
            "claude--v2330-rewind-confirm-code",
            rewind_confirm_code,
            option(2),
            Ok(vec![
                (vec![Key::Down], OptionSelected(2)),
                (vec![Key::Enter], Any),
            ]),
        ),
        (
            "claude--v2330-rewind-confirm-code",
            rewind_confirm_code,
            option(6),
            Ok(vec![
                (vec![Key::Down; 5], OptionSelected(6)),
                (vec![Key::Enter], Any),
            ]),
        ),
        (
            "claude--v2330-rewind-confirm-code",
            rewind_confirm_code,
            option(7),
            Ok(vec![(vec![Key::Esc], Any)]),
        ),
        (
            "claude--v2330-rewind-confirm-code",
            rewind_confirm_code,
            toggle(1),
            refused.clone(),
        ),
        (
            "v95-rewind",
            v95_rewind,
            option(11),
            Ok(vec![(vec![Key::Esc], Any)]),
        ),
        (
            "v32-ask-q2",
            v32,
            toggle(1),
            Ok(vec![(vec![Key::Digit(1)], OptionTicked(1, true))]),
        ),
        (
            "v33-ask-q2-toggled",
            v33,
            toggle(3),
            Ok(vec![(vec![Key::Digit(3)], OptionTicked(3, false))]),
        ),
        (
            "v32-ask-q2",
            v32,
            toggle(6),
            Err(AnswerRefusal::UnknownOption(6)),
        ),
        ("v32-ask-q2", v32, option(1), refused.clone()),
        (
            "v33-ask-q2-toggled",
            v33,
            ChatAnswerKind::Submit,
            Ok(vec![
                (vec![Key::Down; 5], SameDialog),
                (vec![Key::Enter], Any),
            ]),
        ),
        (
            "v36-ask-other-cursor",
            v36,
            ChatAnswerKind::Submit,
            Ok(vec![(vec![Key::Down], SameDialog), (vec![Key::Enter], Any)]),
        ),
        ("v37-ask-other-typed2", v37, toggle(1), refused.clone()),
        ("v36-ask-other-cursor", v36, toggle(2), refused.clone()),
        (
            "v36-ask-other-cursor",
            v36,
            ChatAnswerKind::Back,
            refused.clone(),
        ),
        ("v38-ask-q3", v38, ChatAnswerKind::Submit, refused.clone()),
        (
            "v32-ask-q2",
            v32,
            ChatAnswerKind::TypeSomething {
                text: text("fuzz tests"),
            },
            Ok(vec![
                (vec![Key::Down; 4], OptionSelected(5)),
                (vec![Key::Text(text("A"))], SameDialogMayStay),
                (vec![Key::Backspace], SameDialogMayStay),
                (
                    vec![Key::Text(text("fuzz tests"))],
                    FieldReads(5, text("fuzz tests")),
                ),
                (vec![Key::Up], OptionSelected(4)),
            ]),
        ),
        (
            "v36-ask-other-cursor",
            v36,
            ChatAnswerKind::TypeSomething {
                text: text("fuzz tests"),
            },
            Ok(vec![
                (vec![Key::Text(text("A"))], SameDialogMayStay),
                (vec![Key::Backspace], SameDialogMayStay),
                (
                    vec![Key::Text(text("fuzz tests"))],
                    FieldReads(5, text("fuzz tests")),
                ),
                (vec![Key::Up], OptionSelected(4)),
            ]),
        ),
        ("v38-ask-q3", v38, type_x(), refused.clone()),
        ("v42-ask-review", v42, option(1), Ok(vec![digit(1)])),
        ("v42-ask-review", v42, option(2), Ok(vec![digit(2)])),
        (
            "v42-ask-review",
            v42,
            option(3),
            Err(AnswerRefusal::UnknownOption(3)),
        ),
        (
            "v42-ask-review",
            v42,
            ChatAnswerKind::Back,
            Ok(vec![(vec![Key::Left], Any)]),
        ),
        ("v42-ask-review", v42, type_x(), refused.clone()),
        (
            "v42-ask-review-w40-bar-scrolled",
            v42_scrolled,
            ChatAnswerKind::Back,
            Ok(vec![(vec![Key::Left], Any)]),
        ),
        (
            "v42-ask-review-w40-bar-scrolled",
            v42_scrolled,
            option(1),
            Ok(vec![digit(1)]),
        ),
        (
            "v42-ask-review-w40-bar-scrolled",
            v42_scrolled,
            option(2),
            Ok(vec![digit(2)]),
        ),
        (
            "v42-ask-review-w40-bar-scrolled",
            v42_scrolled,
            option(3),
            Err(AnswerRefusal::UnknownOption(3)),
        ),
    ];
    let agent = agent_registry::default_agent();
    let wrong: Vec<String> = cases
        .into_iter()
        .filter_map(|(name, capture, answer, expected)| {
            let got = recipe_for(&agent, &prompt_of(capture), &answer).map(steps);
            (got != expected)
                .then(|| format!("{name} {answer:?}: wanted {expected:?}, got {got:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "answers built the wrong recipe:\n{}",
        wrong.join("\n")
    );
}
