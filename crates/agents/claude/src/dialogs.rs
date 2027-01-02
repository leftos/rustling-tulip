//! Claude Code's chat screen reader and its answer recipes.
//!
//! [`read`] reads the visible rows of a session's rendered screen into what
//! the chat shows: a full-screen overlay first (an `AskUserQuestion` step
//! with previews among them), then a dialog (permission, plan approval,
//! folder trust, an `AskUserQuestion` step or its review), then the input
//! box. A Heads up notice does not own the keyboard, so it rides along with
//! the input box's own state.
//! [`recipe`] turns an answer to one of those prompts into the keys that
//! give it, each group with the reading the daemon waits for after it.
//! [`read_view`] reads which conversation is in view (the main one or a
//! subagent's) and which part of the screen holds the keys, and
//! [`next_view_key`] gives the one key that moves towards a wanted view.
//!
//! The parsers key on the text Claude Code draws, from 2.1.307 to 2.1.330
//! (the captures in the daemon's `screen/fixtures/`), never on colour, which
//! the rows do not carry; only [`read_queue`] and [`read_compaction_command`] are
//! also told which rows have a background, since nothing else marks a waiting
//! message or a running command. Claude Code 2.1.319 also draws a named session's name in a rule
//! under a permission dialog, the screen's last row.

mod activity;
mod compaction;
mod composer;
mod confirm;
mod heads_up;
mod mcp_servers;
mod model_picker;
mod options;
mod overlay;
mod permission;
mod question;
mod queue;
mod recipes;
mod review;
mod rows;
mod side_panel;
mod view;
mod wrap;

use protocol::{ChatPrompt, ChatScreen, ComposerState};

use composer::{composer, spinner_above, suggestion};
use confirm::{parse_auto_mode, parse_mcp_server, parse_switch_model, parse_trust};
use heads_up::parse_heads_up;
use mcp_servers::parse_mcp_servers;
use model_picker::parse_model_picker;
use overlay::{close_prompt, overlay};
use permission::{parse_permission, parse_plan};
use question::parse_question;
use rows::after_last_rule;
use side_panel::{panel_cut, without_side_panel};

pub(crate) use activity::read_activity;
pub(crate) use compaction::{is_compaction_command, read_compaction, read_compaction_command};
pub(crate) use composer::{clear_draft_recipe, read_draft};
pub(crate) use queue::read_queue;
pub(crate) use recipes::recipe;
#[cfg(test)]
pub(crate) use rows::cells;
pub(crate) use side_panel::left_of_side_panel;
pub(crate) use view::{next_view_key, read_view, read_view_styled, read_work};

#[cfg(test)]
use question::is_single_question_footer;

/// The character a horizontal rule is drawn with.
const RULE_CHAR: char = '─';

/// The marker on the row the cursor is on, and the input box's prompt.
const CURSOR: char = '❯';

/// The prompt a bash-mode input box draws in place of the cursor.
const BASH_MODE: char = '!';

/// The label of the one option an overlay's prompt offers.
const CLOSE_LABEL: &str = "Close";

/// The character the right-hand file panel's left edge is drawn with.
const PANEL_EDGE: char = '│';

/// A multi-select option's box, unticked and ticked.
const BOX_OFF: &str = "[ ]";
const BOX_ON: &str = "[✔]";

/// The label of the option a question's own answer is typed into; a
/// single-choice question draws it with a trailing period.
const TYPE_SOMETHING: &str = "Type something";

/// The option that ends the turn instead of answering; terminal-only.
const CHAT_ABOUT_THIS: &str = "Chat about this";

/// The title row of the review step, the row above its options, and the
/// label of its first option.
const REVIEW_TITLE: &str = "Review your answers";

const SUBMIT_ANSWERS: &str = "Submit answers";

/// What a dialog parser found.
enum Parsed {
    /// The whole dialog, boxed so a half-drawn frame stays small.
    Prompt(Box<ChatPrompt>),
    /// The dialog's header without its footer: a frame still being drawn.
    HalfDrawn,
}

impl Parsed {
    /// The whole dialog `prompt`.
    fn prompt(prompt: ChatPrompt) -> Self {
        Self::Prompt(Box::new(prompt))
    }
}

/// What the screen whose visible rows are `rows` shows the chat; a
/// right-hand file panel is left out, so a dialog drawn beside it reads.
pub(crate) fn read(rows: &[String]) -> ChatScreen {
    let left = left_of_side_panel(rows);
    let rows = left.as_deref().unwrap_or(rows);
    if let Some(prompt) = parse_model_picker(rows) {
        return ChatScreen {
            composer: ComposerState::Dialog,
            prompt: Some(prompt),
        };
    }
    if let Some(overlay) = overlay(rows) {
        return ChatScreen {
            composer: ComposerState::Overlay {
                name: overlay.name.to_owned(),
            },
            prompt: overlay
                .close
                .as_ref()
                .map(|close| close_prompt(close, rows)),
        };
    }
    let start = after_last_rule(rows);
    let dialog = parse_permission(rows, start)
        .or_else(|| parse_plan(rows, start))
        .or_else(|| parse_trust(rows, start))
        .or_else(|| parse_mcp_server(rows, start))
        .or_else(|| parse_mcp_servers(rows, start))
        .or_else(|| parse_switch_model(rows, start))
        .or_else(|| parse_auto_mode(rows, start))
        .or_else(|| parse_question(rows));
    match dialog {
        Some(Parsed::Prompt(prompt)) => ChatScreen {
            composer: ComposerState::Dialog,
            prompt: Some(*prompt),
        },
        Some(Parsed::HalfDrawn) => ChatScreen {
            composer: ComposerState::Dialog,
            prompt: None,
        },
        None => ChatScreen {
            composer: composer(rows),
            prompt: parse_heads_up(rows),
        },
    }
}

/// [`read`] of `rows`, `dim` being `rows` with every character not drawn dim
/// replaced by a space: a box holding only the agent's suggested next
/// prompt, drawn dim, is a suggestion rather than a draft, or working while
/// a spinner shows above it. A right-hand side panel is cut off both.
pub(crate) fn read_styled(rows: &[String], dim: &[String]) -> ChatScreen {
    let cut = without_side_panel(rows, dim);
    let (rows, dim) = panel_cut(rows, dim, cut.as_ref());
    let mut screen = read(rows);
    if screen.composer == ComposerState::Draft
        && let Some((top, text)) = suggestion(rows, dim)
    {
        screen.composer = if spinner_above(&rows[..top]) {
            ComposerState::Working
        } else {
            ComposerState::Suggestion { text }
        };
    }
    screen
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests;

#[cfg(test)]
#[path = "dialogs_v2339_tests.rs"]
mod v2339_tests;

#[cfg(test)]
#[path = "dialogs_v2346_tests.rs"]
mod v2346_tests;

#[cfg(test)]
#[path = "dialogs_v2358_tests.rs"]
mod v2358_tests;
