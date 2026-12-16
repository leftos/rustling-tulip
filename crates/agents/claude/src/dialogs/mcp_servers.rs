//! Reads the dialog that lists several new MCP servers to enable.

use protocol::{ChatOption, ChatPromptKind};

use super::rows::{find, hint_is, indent_of, prompt, text_block};
use super::{BOX_OFF, BOX_ON, CURSOR, Parsed};

/// What follows the count on the row that opens the dialog for several new
/// MCP servers: `3 new MCP servers found in this project`.
const MCP_SERVERS_TITLE_TAIL: &str = " new MCP servers found in this project";

/// The footer of the dialog for several new MCP servers.
const MCP_SERVERS_FOOTER: &str = "Space to select · Esc to reject all";

/// The submit row under the servers of the dialog for several new MCP
/// servers.
const ENABLE_SELECTED: &str = "Enable selected";

/// Whether `row` opens the dialog for several new MCP servers: a count, then
/// [`MCP_SERVERS_TITLE_TAIL`]. The single server's dialog opens with
/// [`MCP_SERVER_ANCHOR`] instead.
fn is_mcp_servers_title(row: &str) -> bool {
    mcp_servers_count(row).is_some()
}

/// The count of servers the title row `row` names, when it is the title of
/// the dialog for several new MCP servers.
fn mcp_servers_count(row: &str) -> Option<usize> {
    let text = row.trim();
    let tail = text.trim_start_matches(|c: char| c.is_ascii_digit());
    if !tail.starts_with(MCP_SERVERS_TITLE_TAIL) {
        return None;
    }
    text[..text.len() - tail.len()].parse().ok()
}

/// The marks the server list draws in the cursor's column on its first and
/// last shown rows once it holds more servers than it shows.
const SCROLL_MARKS_UP_DOWN: [char; 2] = ['↑', '↓'];

/// One row of the list in the dialog for several new MCP servers.
pub(super) enum ServerRow<'a> {
    /// A server's checkbox row: its name, whether it is ticked, and whether
    /// the cursor is on it.
    Server {
        name: &'a str,
        ticked: bool,
        cursor: bool,
    },
    /// The `Enable selected` row, and whether the cursor is on it.
    Enable { cursor: bool },
}

/// `row` read as a row of the server list: `❯` on the cursor's row (`↑` or
/// `↓` there on a scrolled list's end rows, which are not the cursor's), then
/// `[✔]` or `[ ]` and the server's name, or `Enable selected`.
pub(super) fn server_row(row: &str) -> Option<ServerRow<'_>> {
    let text = row.trim();
    let (cursor, rest) = match text.strip_prefix(CURSOR) {
        Some(rest) => (true, rest.trim_start()),
        None => (
            false,
            text.strip_prefix(SCROLL_MARKS_UP_DOWN)
                .map_or(text, str::trim_start),
        ),
    };
    if rest == ENABLE_SELECTED {
        return Some(ServerRow::Enable { cursor });
    }
    let (ticked, name) = match rest.strip_prefix(BOX_ON) {
        Some(name) => (true, name),
        None => (false, rest.strip_prefix(BOX_OFF)?),
    };
    Some(ServerRow::Server {
        name: name.trim(),
        ticked,
        cursor,
    })
}

/// The servers of a server list, numbered from 1 in order, each selected
/// when ticked, and the row the cursor is on: a server's number, or the
/// number after the last server's for `Enable selected`; `None` when the
/// list has no `Enable selected` row or no cursor yet.
fn server_list(rows: &[String]) -> Option<(Vec<ChatOption>, u32)> {
    let mut options = Vec::new();
    let mut cursor = None;
    let mut enable = false;
    let mut next: u32 = 1;
    for row in rows {
        match server_row(row) {
            Some(ServerRow::Server {
                name,
                ticked,
                cursor: on,
            }) => {
                cursor = cursor.or(on.then_some(next));
                options.push(ChatOption {
                    number: next,
                    label: name.to_owned(),
                    description: None,
                    selected: ticked,
                });
                next += 1;
            }
            Some(ServerRow::Enable { cursor: on }) => {
                enable = true;
                cursor = cursor.or(on.then_some(next));
            }
            None => {}
        }
    }
    if !enable || options.is_empty() {
        return None;
    }
    Some((options, cursor?))
}

/// The dialog Claude Code shows at start for several new MCP servers a
/// project names: `<n> new MCP servers found in this project`, the notice,
/// one checkbox row per server (all ticked at first), `Enable selected` and
/// the `Space to select · Esc to reject all` footer. It reads as a
/// multi-select [`ChatPromptKind::McpServer`]: the servers its options,
/// ticked ones selected, the cursor on `Enable selected` being the number
/// after the last server's.
///
/// A list holding more servers than the title's count shows is windowed:
/// its rows cannot be told apart by number as it scrolls, so the prompt
/// offers no server and no cursor, and is answered in the terminal.
pub(super) fn parse_mcp_servers(rows: &[String], start: usize) -> Option<Parsed> {
    let anchor = find(rows, start, is_mcp_servers_title)?;
    let count = mcp_servers_count(&rows[anchor]).unwrap_or(0);
    let Some(footer) = find(rows, anchor + 1, |row| {
        hint_is(row.trim(), MCP_SERVERS_FOOTER)
    }) else {
        return Some(Parsed::HalfDrawn);
    };
    let first = find(rows, anchor + 1, |row| server_row(row).is_some()).filter(|&i| i < footer);
    let Some((first, (mut options, cursor))) =
        first.and_then(|first| Some((first, server_list(&rows[first..footer])?)))
    else {
        return Some(Parsed::HalfDrawn);
    };
    let windowed = count > options.len();
    if windowed {
        options.clear();
    }
    let notice: Vec<&str> = rows[anchor + 1..first].iter().map(String::as_str).collect();
    let mut prompt = prompt(
        ChatPromptKind::McpServer,
        rows[anchor].trim().to_owned(),
        text_block(&notice, indent_of(&rows[anchor])),
        options,
    );
    prompt.multi = true;
    prompt.cursor = (!windowed).then_some(cursor);
    Some(Parsed::prompt(prompt))
}
