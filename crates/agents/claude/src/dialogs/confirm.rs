//! Reads the plain confirm dialogs: folder trust, a new MCP server, auto mode
//! and the switch-model check.

use protocol::{ChatOption, ChatPromptKind};

use super::rows::{find, hint_contains, indent_of, numbered, prompt, text_block};
use super::{CURSOR, Parsed};

/// A folder trust dialog: `Accessing workspace:` and its path, the notice,
/// the options (numbered or not) and the `Enter to confirm · Esc to cancel`
/// footer.
pub(super) fn parse_trust(rows: &[String], start: usize) -> Option<Parsed> {
    let anchor = find(rows, start, |row| row.trim() == "Accessing workspace:");
    let footer = find(rows, start, |row| hint_contains(row, CONFIRM_FOOTER));
    let trust_row = find(rows, start, |row| row.contains("Yes, I trust this folder"));
    if anchor.is_none() && (trust_row.is_none() || footer.is_none()) {
        return None;
    }
    let Some(footer) = footer else {
        return Some(Parsed::HalfDrawn);
    };
    let (block_start, block_end) = options_block(rows, start, footer);
    let options = trust_options(&rows[block_start..block_end]);
    if options.is_empty() {
        return Some(Parsed::HalfDrawn);
    }
    let (subject, body) = trust_text(rows, anchor, block_start);
    Some(Parsed::prompt(prompt(
        ChatPromptKind::Trust,
        subject,
        body,
        options,
    )))
}

/// The footer of the trust, new-MCP-server and Switch model? dialogs.
const CONFIRM_FOOTER: &str = "Enter to confirm · Esc to cancel";

/// The new-MCP-server dialog's footer from Claude Code 2.1.346 on.
const MCP_SERVER_REJECT_FOOTER: &str = "Enter to confirm · Esc to reject";

/// The row that opens a new-MCP-server dialog, the server's name after it.
const MCP_SERVER_ANCHOR: &str = "New MCP server found in this project:";

/// A new-MCP-server dialog: `New MCP server found in this project:` and
/// the server's name, the notice, the unnumbered options and the `Enter to
/// confirm · Esc to cancel` footer, `enter to confirm · esc to reject` from
/// Claude Code 2.1.346 on.
pub(super) fn parse_mcp_server(rows: &[String], start: usize) -> Option<Parsed> {
    let anchor = find(rows, start, |row| {
        row.trim_start().starts_with(MCP_SERVER_ANCHOR)
    })?;
    let Some(footer) = find(rows, anchor + 1, |row| {
        hint_contains(row, CONFIRM_FOOTER) || hint_contains(row, MCP_SERVER_REJECT_FOOTER)
    }) else {
        return Some(Parsed::HalfDrawn);
    };
    let (block_start, block_end) = options_block(rows, anchor + 1, footer);
    let options = trust_options(&rows[block_start..block_end]);
    if options.is_empty() {
        return Some(Parsed::HalfDrawn);
    }
    let name = rows[anchor]
        .trim()
        .strip_prefix(MCP_SERVER_ANCHOR)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let notice: Vec<&str> = rows[anchor + 1..block_start]
        .iter()
        .map(String::as_str)
        .collect();
    Some(Parsed::prompt(prompt(
        ChatPromptKind::McpServer,
        name,
        text_block(&notice, indent_of(&rows[anchor])),
        options,
    )))
}

/// The title row of the dialog that offers auto mode as the default
/// permission mode, which is also its subject.
const AUTO_MODE_TITLE: &str = "Make auto mode your default permission mode?";

/// The dialog Claude Code shows at start offering auto mode as the default
/// permission mode: the title, its explanation and two unnumbered options,
/// `Yes, set auto mode as my default permission mode` and `No, keep <mode>`
/// naming the mode in use, with no footer under them. It reads as a
/// [`ChatPromptKind::Confirm`]; options with no cursor row yet are a frame
/// still being drawn.
pub(super) fn parse_auto_mode(rows: &[String], start: usize) -> Option<Parsed> {
    let anchor = find(rows, start, |row| row.trim() == AUTO_MODE_TITLE)?;
    // The options are the block holding the cursor's row: typing while the
    // dialog is up draws a hint block under them.
    let Some(cursor) = find(rows, anchor + 1, |row| row.trim_start().starts_with(CURSOR)) else {
        return Some(Parsed::HalfDrawn);
    };
    let end = find(rows, cursor, |row| row.trim().is_empty()).unwrap_or(rows.len());
    let (block_start, block_end) = options_block(rows, anchor + 1, end);
    let options = trust_options(&rows[block_start..block_end]);
    let explanation: Vec<&str> = rows[anchor + 1..block_start]
        .iter()
        .map(String::as_str)
        .collect();
    Some(Parsed::prompt(prompt(
        ChatPromptKind::Confirm,
        AUTO_MODE_TITLE.to_owned(),
        text_block(&explanation, indent_of(&rows[anchor])),
        options,
    )))
}

/// The title row of the dialog that asks before switching a conversation's
/// model.
const SWITCH_MODEL_TITLE: &str = "Switch model?";

/// The Switch model? dialog the picker's `s` opens after a turn: the title,
/// its explanation, the two options and the `Enter to confirm · Esc to
/// cancel` footer.
pub(super) fn parse_switch_model(rows: &[String], start: usize) -> Option<Parsed> {
    let anchor = (start..rows.len())
        .rev()
        .find(|&index| rows[index].trim() == SWITCH_MODEL_TITLE)?;
    let Some(footer) = find(rows, anchor + 1, |row| hint_contains(row, CONFIRM_FOOTER)) else {
        return Some(Parsed::HalfDrawn);
    };
    let (block_start, block_end) = options_block(rows, anchor + 1, footer);
    let options = trust_options(&rows[block_start..block_end]);
    if options.is_empty() {
        return Some(Parsed::HalfDrawn);
    }
    let explanation: Vec<&str> = rows[anchor + 1..block_start]
        .iter()
        .map(String::as_str)
        .collect();
    Some(Parsed::prompt(prompt(
        ChatPromptKind::Confirm,
        SWITCH_MODEL_TITLE.to_owned(),
        text_block(&explanation, indent_of(&rows[anchor])),
        options,
    )))
}

/// The bounds of the options block over a dialog's `footer`: the run of
/// non-blank rows that ends nearest above it, starting no higher than
/// `from`.
fn options_block(rows: &[String], from: usize, footer: usize) -> (usize, usize) {
    let block_end = (from..footer)
        .rev()
        .find(|&index| !rows[index].trim().is_empty())
        .map_or(footer, |index| index + 1);
    let block_start = (from..block_end)
        .rev()
        .find(|&index| rows[index].trim().is_empty())
        .map_or(from, |index| index + 1);
    (block_start, block_end)
}

/// The options of a trust or new-MCP-server dialog: a printed number when
/// the build numbers them, else the row's 1-based position.
fn trust_options(rows: &[String]) -> Vec<ChatOption> {
    rows.iter()
        .zip(1..)
        .map(|(row, position)| {
            if let Some(option) = numbered(row) {
                return ChatOption {
                    number: option.number,
                    label: option.label.to_owned(),
                    description: None,
                    selected: option.selected,
                };
            }
            let text = row.trim();
            let label = text.strip_prefix(CURSOR);
            ChatOption {
                number: position,
                label: label.unwrap_or(text).trim().to_owned(),
                description: None,
                selected: label.is_some(),
            }
        })
        .collect()
}

/// The trust dialog's subject (the folder's path) and body (the notice),
/// from the rows between `Accessing workspace:` and the options.
fn trust_text(rows: &[String], anchor: Option<usize>, options_start: usize) -> (String, String) {
    let Some(anchor) = anchor else {
        return (String::new(), String::new());
    };
    let path = find(rows, anchor + 1, |row| !row.trim().is_empty()).filter(|&i| i < options_start);
    let Some(path) = path else {
        return (String::new(), String::new());
    };
    let notice: Vec<&str> = rows[path + 1..options_start]
        .iter()
        .map(String::as_str)
        .collect();
    let indent = indent_of(&rows[path]);
    (rows[path].trim().to_owned(), text_block(&notice, indent))
}
