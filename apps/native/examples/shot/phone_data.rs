//! The phone shots' fixture data: layouts, screens and host listings.

use chrono::{DateTime, Utc};
use protocol::{DaemonMessage, DirEntry, PathKind};

use crate::consts::{
    PHONE_LINEAR_ISSUE, PHONE_LINEAR_TITLE, PHONE_TERMINAL_SESSION, SHOT_TAILNET_HOST,
};
use crate::view::View;

/// The line the `phone-linear` shot's shell prints under its screen, naming
/// [`PHONE_LINEAR_ISSUE`].
const PHONE_LINEAR_LINE: &str = "see RT-12 for the fix";

/// The screen session `session_id`'s scrollback replays in `view`: the
/// `phone-linear` shot's shell prints [`PHONE_LINEAR_LINE`] under its
/// screen.
pub(super) fn scrollback_screen(view: View, session_id: &str) -> String {
    let screen = screen_for(session_id);
    if view == View::PhoneLinear && session_id == PHONE_TERMINAL_SESSION {
        format!("{screen}\r\n{PHONE_LINEAR_LINE}")
    } else {
        screen
    }
}

/// The Linear context of the `phone-linear` and Plan detail shots' host: a
/// key, workspace `acme` and the team `RT`.
pub(super) fn phone_linear_context() -> DaemonMessage {
    DaemonMessage::LinearContext {
        team_keys: vec!["RT".to_owned()],
        workspace: Some("acme".to_owned()),
        key_configured: true,
    }
}

/// The `phone-linear` shot host's answer to the card's ask: a fresh copy
/// of [`PHONE_LINEAR_ISSUE`], In Progress, High, with every field set.
pub(super) fn phone_linear_issues(now: DateTime<Utc>) -> DaemonMessage {
    let issue = protocol::LinearIssue {
        identifier: PHONE_LINEAR_ISSUE.to_owned(),
        title: PHONE_LINEAR_TITLE.to_owned(),
        url: format!("https://linear.app/acme/issue/{PHONE_LINEAR_ISSUE}"),
        state: Some(protocol::LinearState {
            name: "In Progress".to_owned(),
            kind: protocol::LinearStateKind::Started,
            color: "#f2c94c".to_owned(),
        }),
        priority: 2,
        priority_label: "High".to_owned(),
        project: Some("Mobile app".to_owned()),
        releases: vec!["vNext".to_owned()],
        assignee: Some("Ada Lovelace".to_owned()),
        updated_at: Some(now - chrono::Duration::hours(3)),
        completed_at: None,
        fetched_at: now,
        stale: false,
    };
    DaemonMessage::LinearIssues {
        issues: vec![issue],
    }
}

/// The copies-folder path of a fetch of `host_path` from the shot's host.
pub(super) fn shot_phone_local_path(host_path: &str) -> String {
    format!("{SHOT_TAILNET_HOST}/root{host_path}")
}

/// The folder the `phone-browser` shot's browser opens at on "box".
pub(super) const SHOT_BROWSE_PATH: &str = "/Users/builder/source/rustling-tulip";

/// The cursor of the `phone-browser` shot's second page.
const SHOT_BROWSE_CURSOR: &str = "page-2";

/// The rows the `phone-browser` shot's browser lists: both pages' entries,
/// the hidden ones left out.
pub(super) const SHOT_BROWSE_ROWS: [&str; 10] = [
    "apps",
    "crates",
    "docs",
    "tools",
    "Cargo.lock",
    "Cargo.toml",
    "README.md",
    "deny.toml",
    "rt.ps1",
    "rust-toolchain.toml",
];

/// "box"'s answer to the `phone-browser` shot's host info request `id`: a
/// Mac.
pub(super) fn shot_host_info(id: &str) -> DaemonMessage {
    DaemonMessage::HostInfo {
        id: id.to_owned(),
        os: protocol::HostOsKind::MacOs,
        home: Some("/Users/builder".to_owned()),
        roots: vec!["/".to_owned()],
    }
}

/// One entry of the `phone-browser` shot's listing, changed `hours` before
/// `now`.
fn shot_dir_entry(now: DateTime<Utc>, name: &str, size: Option<u64>, hours: i64) -> DirEntry {
    DirEntry {
        name: name.to_owned(),
        kind: if size.is_some() {
            PathKind::File
        } else {
            PathKind::Dir
        },
        size: size.unwrap_or(0),
        modified: Some((now - chrono::Duration::hours(hours)).timestamp_millis()),
        link: false,
        hidden: name.starts_with('.'),
    }
}

/// "box"'s answer to the `phone-browser` shot's listing `id`: the folders
/// and the first files with a cursor, then for that cursor the rest.
pub(super) fn shot_dir_listing(
    now: DateTime<Utc>,
    id: &str,
    cursor: Option<&str>,
) -> DaemonMessage {
    let (entries, next_cursor) = if cursor == Some(SHOT_BROWSE_CURSOR) {
        (
            vec![
                shot_dir_entry(now, "deny.toml", Some(1_204), 24 * 40),
                shot_dir_entry(now, "rt.ps1", Some(48_310), 30),
                shot_dir_entry(now, "rust-toolchain.toml", Some(96), 24 * 400),
            ],
            None,
        )
    } else {
        (
            vec![
                shot_dir_entry(now, ".git", None, 1),
                shot_dir_entry(now, "apps", None, 2),
                shot_dir_entry(now, "crates", None, 5),
                shot_dir_entry(now, "docs", None, 26),
                shot_dir_entry(now, "tools", None, 24 * 9),
                shot_dir_entry(now, ".gitignore", Some(312), 24 * 60),
                shot_dir_entry(now, "Cargo.lock", Some(184_532), 3),
                shot_dir_entry(now, "Cargo.toml", Some(4_820), 3),
                shot_dir_entry(now, "README.md", Some(12_406), 24 * 3),
            ],
            Some(SHOT_BROWSE_CURSOR.to_owned()),
        )
    };
    DaemonMessage::DirListing {
        id: id.to_owned(),
        path: SHOT_BROWSE_PATH.to_owned(),
        entries,
        next_cursor,
        error: None,
    }
}

/// The screen a session's scrollback replays.
fn screen_for(session_id: &str) -> String {
    let lines = match session_id {
        "s-shell" | PHONE_TERMINAL_SESSION => SHELL_SCREEN,
        "s-review" => CLAUDE_REVIEW_SCREEN,
        "s-petal" => CLAUDE_WORKING_SCREEN,
        _ => CLAUDE_IDLE_SCREEN,
    };
    lines.join("\r\n")
}

const CLAUDE_WORKING_SCREEN: &[&str] = &[
    "\x1b[90m>\x1b[0m Tighten the footer pill spacing and use the petal palette",
    "",
    "\x1b[32m●\x1b[0m \x1b[1mRead\x1b[0m(apps/native/src/footer.rs)",
    "  \x1b[90m⎿  Read 212 lines\x1b[0m",
    "",
    "\x1b[32m●\x1b[0m \x1b[1mUpdate\x1b[0m(apps/native/src/footer.rs)",
    "  \x1b[90m⎿  Updated footer.rs with 6 additions and 3 removals\x1b[0m",
    "",
    "\x1b[37m●\x1b[0m The pill now sits PILL_GAP (6 px) from the status text",
    "  and takes the petal accent. Running the sidebar specs next.",
    "",
    "\x1b[32m●\x1b[0m \x1b[1mBash\x1b[0m(cargo test -p rustling-tulip-native --test ui_sidebar)",
    "  \x1b[90m⎿  Running…\x1b[0m",
    "",
    "\x1b[38;5;209m✻ Brewing…\x1b[0m \x1b[90m(38s · ↑ 2.1k tokens · esc to interrupt)\x1b[0m",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "> ",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "  \x1b[38;5;177m⏵⏵ accept edits on\x1b[0m \x1b[90m(shift+tab to cycle)\x1b[0m\x1b[?25l",
];

const CLAUDE_IDLE_SCREEN: &[&str] = &[
    "\x1b[90m>\x1b[0m Summarize what changed since the last release",
    "",
    "\x1b[37m●\x1b[0m Three changes landed since v0.9.2: the recover dialog",
    "  keeps the chosen conversation, the METAR parser accepts RMK groups,",
    "  and the strip layout keeps its column widths across restarts.",
    "",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "> ",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "  \x1b[90m? for shortcuts\x1b[0m\x1b[?25l",
];

const CLAUDE_REVIEW_SCREEN: &[&str] = &[
    "\x1b[90m>\x1b[0m Review diff_model.rs for the hunk-merge edge cases",
    "",
    "\x1b[37m●\x1b[0m Two hunks one context line apart merge into one; the tests",
    "  cover a gap of three but not of one. Added that case.",
    "",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "> ",
    "\x1b[90m──────────────────────────────────────────────────────────────────\x1b[0m",
    "  \x1b[90m? for shortcuts\x1b[0m\x1b[?25l",
];

const SHELL_SCREEN: &[&str] = &[
    "\x1b[32mPS\x1b[0m D:\\src\\rustling-tulip> git log --oneline -3",
    "\x1b[33m3de017a\x1b[0m (\x1b[36mHEAD -> main\x1b[0m, \x1b[31morigin/main\x1b[0m) docs: plan agent CLI self-update",
    "\x1b[33m87a6270\x1b[0m docs: record Petal build-time rulings for PT.5-PT.9",
    "\x1b[33m3ee329a\x1b[0m docs: plan built-in claude-swap accounts and CLI self-update",
    "\x1b[32mPS\x1b[0m D:\\src\\rustling-tulip> cargo test -p protocol hello_decodes",
    "\x1b[1;32m    Finished\x1b[0m `test` profile [unoptimized + debuginfo] target(s) in 0.41s",
    "running 2 tests",
    "test tests::hello_decodes_with_scalar_only ... \x1b[32mok\x1b[0m",
    "test tests::hello_decodes_with_range_field ... \x1b[32mok\x1b[0m",
    "",
    "test result: \x1b[32mok\x1b[0m. 2 passed; 0 failed; 0 ignored; 0 measured; 119 filtered out",
    "",
    "\x1b[32mPS\x1b[0m D:\\src\\rustling-tulip> ",
];
