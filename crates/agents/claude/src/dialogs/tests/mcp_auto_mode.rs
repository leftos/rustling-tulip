//! The MCP server dialogs and the auto mode dialog.

use agent_api::{AnswerRefusal, Key, RecipeStep, ScreenExpect};
use protocol::{ChatAnswerKind, ChatPrompt, ChatPromptKind, ChatScreen, ComposerState};

use super::support::{boxed, capture, labels, permission, prompt_in, rows, rule};
use crate::dialogs::mcp_servers::server_row;
use crate::dialogs::{read, recipe};

/// A new-MCP-server dialog naming `rt-driver`, the cursor on its third
/// option.
fn mcp_server_dialog() -> Vec<String> {
    let mut screen = vec![rule()];
    screen.extend(rows(&[
        "  New MCP server found in this project: rt-driver",
        "",
        "  MCP servers may execute code.",
        "",
        "    Use this MCP server",
        "    Use this and all future MCP servers in this project",
        "  ❯ Continue without using this MCP server",
        "",
        "  Enter to confirm · Esc to cancel",
    ]));
    screen
}

#[test]
fn an_mcp_server_dialog_reads_its_name_options_and_cursor() {
    let screen = read(&mcp_server_dialog());
    assert_eq!(screen.composer, ComposerState::Dialog);
    assert_eq!(
        labels(&screen),
        [
            (1, "Use this MCP server".to_owned()),
            (
                2,
                "Use this and all future MCP servers in this project".to_owned()
            ),
            (3, "Continue without using this MCP server".to_owned()),
        ]
    );
    let prompt = screen.prompt.expect("an MCP server prompt");
    assert_eq!(prompt.kind, ChatPromptKind::McpServer);
    assert_eq!(prompt.subject, "rt-driver");
    assert_eq!(prompt.body, "MCP servers may execute code.");
    assert_eq!(prompt.cursor, Some(3));
}

#[test]
fn an_mcp_server_option_moves_the_cursor_then_enters() {
    let prompt = read(&mcp_server_dialog()).prompt.expect("a prompt");
    let pick = |number| recipe(&prompt, &ChatAnswerKind::Option { number }).map(|r| r.steps);
    assert_eq!(
        pick(1),
        Ok(vec![
            RecipeStep {
                keys: vec![Key::Up, Key::Up],
                expect: ScreenExpect::OptionSelected(1),
            },
            RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::DialogGone,
            },
        ])
    );
    assert_eq!(
        pick(3),
        Ok(vec![RecipeStep {
            keys: vec![Key::Enter],
            expect: ScreenExpect::DialogGone,
        }])
    );
}

#[test]
fn a_trust_dialog_still_reads_as_trust_beside_the_mcp_parser() {
    let mut screen = vec![rule()];
    screen.extend(rows(&[
        " Accessing workspace:",
        "",
        " C:\\proj",
        "",
        " ❯ 1. Yes, I trust this folder",
        "   2. No, exit",
        "",
        " Enter to confirm · Esc to cancel",
    ]));
    let prompt = read(&screen).prompt.expect("a trust prompt");
    assert_eq!(prompt.kind, ChatPromptKind::Trust);
    assert_eq!(prompt.subject, "C:\\proj");
}

#[test]
fn mcp_named_elsewhere_is_no_mcp_server_dialog() {
    let transcript = boxed(
        &[
            "● The MCP server rt-driver is set up.",
            "  New MCP server found in this project: rt-driver",
        ],
        &["> "],
    );
    let screen = read(&transcript);
    assert_eq!(screen.prompt, None, "a transcript row is no dialog");
    assert_ne!(screen.composer, ComposerState::Dialog);
}

#[test]
fn an_mcp_server_dialog_without_its_footer_is_half_drawn() {
    let mut screen = mcp_server_dialog();
    screen.truncate(screen.len() - 2);
    assert_eq!(
        read(&screen),
        ChatScreen {
            composer: ComposerState::Dialog,
            prompt: None,
        }
    );
}

/// Claude Code 2.1.330's auto-mode dialog, the cursor on Yes, on No, and
/// on No at 60 columns, from the daemon's screen fixtures.
const AUTO_MODE: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/v330-auto-mode.txt");
const AUTO_MODE_DOWN: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/v330-auto-mode-down.txt");
const AUTO_MODE_W60: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/v330-auto-mode-w60.txt");

/// The auto-mode dialog's two options as the captures draw them.
fn auto_mode_options() -> Vec<(u32, String)> {
    vec![
        (
            1,
            "Yes, set auto mode as my default permission mode".to_owned(),
        ),
        (2, "No, keep manual mode".to_owned()),
    ]
}

#[test]
fn an_auto_mode_dialog_reads_its_title_options_and_cursor() {
    for (name, text, cursor) in [
        ("first", AUTO_MODE, 1),
        ("down", AUTO_MODE_DOWN, 2),
        ("w60", AUTO_MODE_W60, 2),
    ] {
        let screen = read(&capture(text));
        assert_eq!(screen.composer, ComposerState::Dialog, "{name}");
        assert_eq!(labels(&screen), auto_mode_options(), "{name}");
        let prompt = screen.prompt.expect("an auto-mode prompt");
        assert_eq!(prompt.kind, ChatPromptKind::Confirm, "{name}");
        assert_eq!(
            prompt.subject, "Make auto mode your default permission mode?",
            "{name}"
        );
        assert_eq!(prompt.cursor, Some(cursor), "{name}");
        assert!(!prompt.multi, "{name}");
    }
    let wide = prompt_in(AUTO_MODE);
    assert_eq!(
        wide.body,
        "Auto mode lets Claude handle permission prompts automatically. Claude checks each tool \
             call for risky actions and\nprompt injection before executing, runs the ones it assesses \
             as lower-risk, and blocks the rest."
    );
    let narrow = prompt_in(AUTO_MODE_W60);
    assert_eq!(
        narrow.body,
        "Auto mode lets Claude handle permission prompts\nautomatically. Claude checks each tool \
             call for risky\nactions and prompt injection before executing, runs the\nones it \
             assesses as lower-risk, and blocks the rest."
    );
}

#[test]
fn an_auto_mode_dialog_without_its_options_is_half_drawn() {
    let mut screen = vec![rule()];
    screen.extend(rows(&[
        "  Make auto mode your default permission mode?",
        "",
        "  Auto mode lets Claude handle permission prompts automatically.",
    ]));
    assert_eq!(
        read(&screen),
        ChatScreen {
            composer: ComposerState::Dialog,
            prompt: None,
        }
    );
}

#[test]
fn an_auto_mode_title_quoted_in_the_transcript_is_no_dialog() {
    let transcript = boxed(
        &[
            "● Claude asked:",
            "  Make auto mode your default permission mode?",
            "  ❯ Yes, set auto mode as my default permission mode",
        ],
        &["> "],
    );
    let screen = read(&transcript);
    assert_eq!(screen.prompt, None, "a transcript row is no dialog");
    assert_ne!(screen.composer, ComposerState::Dialog);
}

/// Claude Code 2.1.330's dialog for three new MCP servers: the cursor on
/// the first, on the second, the second unticked, the cursor on `Enable
/// selected`, and at 60 columns on the third, from the daemon's fixtures.
const MCP_SERVERS: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/v330-mcp-servers.txt");
const MCP_SERVERS_DOWN: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/v330-mcp-servers-down.txt");
const MCP_SERVERS_TOGGLED: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/v330-mcp-servers-toggled.txt");
const MCP_SERVERS_ON_ENABLE: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/v330-mcp-servers-on-enable.txt");
const MCP_SERVERS_W60: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/v330-mcp-servers-w60.txt");

/// The ticked servers' numbers of a prompt.
fn ticked(prompt: &ChatPrompt) -> Vec<u32> {
    prompt
        .options
        .iter()
        .filter(|option| option.selected)
        .map(|option| option.number)
        .collect()
}

#[test]
fn an_mcp_servers_dialog_reads_its_servers_ticks_and_cursor() {
    let servers = vec![
        (1, "rt-driver".to_owned()),
        (2, "alpha-notes".to_owned()),
        (3, "beta-search".to_owned()),
    ];
    for (name, text, ticks, cursor) in [
        ("first", MCP_SERVERS, vec![1, 2, 3], 1),
        ("down", MCP_SERVERS_DOWN, vec![1, 2, 3], 2),
        ("toggled", MCP_SERVERS_TOGGLED, vec![1, 3], 2),
        ("on-enable", MCP_SERVERS_ON_ENABLE, vec![1, 3], 4),
        ("w60", MCP_SERVERS_W60, vec![1, 3], 3),
    ] {
        let screen = read(&capture(text));
        assert_eq!(screen.composer, ComposerState::Dialog, "{name}");
        assert_eq!(labels(&screen), servers, "{name}");
        let prompt = screen.prompt.expect("an MCP servers prompt");
        assert_eq!(prompt.kind, ChatPromptKind::McpServer, "{name}");
        assert!(prompt.multi, "{name}");
        assert_eq!(
            prompt.subject, "3 new MCP servers found in this project",
            "{name}"
        );
        assert_eq!(ticked(&prompt), ticks, "{name}");
        assert_eq!(prompt.cursor, Some(cursor), "{name}: 4 is Enable selected");
    }
    assert_eq!(
        prompt_in(MCP_SERVERS).body,
        "Select any you wish to enable.\n\nMCP servers may execute code or access system \
             resources. All tool calls require approval. Learn more in the MCP\ndocumentation."
    );
}

#[test]
fn an_mcp_servers_dialog_without_its_footer_is_half_drawn() {
    let mut screen = capture(MCP_SERVERS);
    let footer = screen
        .iter()
        .position(|row| row.contains("Esc to reject all"))
        .expect("the footer");
    screen.truncate(footer);
    assert_eq!(
        read(&screen),
        ChatScreen {
            composer: ComposerState::Dialog,
            prompt: None,
        }
    );
}

#[test]
fn an_mcp_servers_title_quoted_in_the_transcript_is_no_dialog() {
    let transcript = boxed(
        &[
            "● Claude Code said:",
            "  3 new MCP servers found in this project",
            "    [✔] rt-driver",
        ],
        &["> "],
    );
    let screen = read(&transcript);
    assert_eq!(screen.prompt, None, "a transcript row is no dialog");
    assert_ne!(screen.composer, ComposerState::Dialog);
}

#[test]
fn a_scroll_arrow_in_the_cursor_column_is_a_plain_server_row() {
    for row in ["  ↓ [✔] delta-files", "  ↑ [ ] alpha-notes"] {
        assert!(
            matches!(
                server_row(row),
                Some(crate::dialogs::mcp_servers::ServerRow::Server { cursor: false, .. })
            ),
            "{row:?} is a server row without the cursor"
        );
    }
}

/// Six servers, five shown, the fifth drawn with the list's `↓`.
const MCP_SERVERS_6: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/v330-mcp-servers-6-synthesized.txt");

#[test]
fn a_windowed_mcp_servers_list_offers_nothing_to_answer() {
    let screen = read(&capture(MCP_SERVERS_6));
    assert_eq!(screen.composer, ComposerState::Dialog);
    let prompt = screen.prompt.expect("the dialog still shows a prompt");
    assert_eq!(prompt.kind, ChatPromptKind::McpServer);
    assert!(
        prompt.options.is_empty(),
        "no server can be told by its number"
    );
    assert_eq!(prompt.cursor, None);
    assert_eq!(
        recipe(&prompt, &ChatAnswerKind::Submit),
        Err(AnswerRefusal::NotThisDialog)
    );
    assert_eq!(
        recipe(&prompt, &ChatAnswerKind::Toggle { number: 1 }),
        Err(AnswerRefusal::UnknownOption(1))
    );
}

#[test]
fn an_auto_mode_dialog_with_a_hint_under_it_keeps_its_options() {
    let hint = include_str!(
        "../../../../../daemon/src/screen/fixtures/v330-auto-mode-hint-synthesized.txt"
    );
    let screen = read(&capture(hint));
    assert_eq!(labels(&screen), auto_mode_options());
    assert_eq!(screen.prompt.expect("a prompt").cursor, Some(1));
}

#[test]
fn can_amend_is_off_without_tab_to_amend() {
    let screen = read(&permission(
        &[
            " ❯ 1. Yes, and tell Claude what to do next",
            "   2. Yes, and don’t ask again for: python *",
            "   3. No",
        ],
        Some(" Esc to cancel"),
    ));
    let prompt = screen.prompt.expect("a prompt");
    assert!(!prompt.can_amend);
    assert_eq!(
        prompt.options[0].label,
        "Yes, and tell Claude what to do next"
    );
    assert!(prompt.options[0].selected);
    assert_eq!(prompt.always_allow_tip.as_deref(), Some("python *"));
}
