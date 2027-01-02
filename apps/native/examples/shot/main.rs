//! Writes a PNG of the native client's real window showing one view, filled
//! with fixed fake content by a scripted fake daemon. No daemon starts, and
//! the user's config dir and live sessions are never read or written. The
//! window opens cloaked and is never activated, so it never shows on screen
//! or takes focus; its pixels are read with `PrintWindow`.
//!
//! `cargo run -p rustling-tulip-native --example shot -- [<view>] [<out.png>]`
//!
//! Views: `main` (the default: the sidebar and a split tab), `main-compact`
//! (the same window with the sidebar's leaves one line each), `main-tabs`
//! (the same window with the sidebar grouped by tab, `s-petal` running the
//! `subagents` shot's subagents), `main-narrow`
//! (the tulip tab split three ways, its narrow headers' buttons in their ⋯
//! menus), `source-control`, `diff`, `diff-wrap` (the same diff with two long
//! lines, one of them changed, and wrap on), `settings`, `spawn` (the spawn dialog with its
//! Target dropdown open), `viewer` (a viewer tab
//! over a small Rust file, scrolled to a line) and `viewer-md` (a viewer tab
//! over a Markdown file, rendered), `dashboard`, `dashboard-repo` (the
//! Dashboard's By repo lanes over the same sessions, a dispatch run's bar in
//! its chart, and the plan strips of a repo with five To do issues and of one
//! with none), `dashboard-repo-narrow` (the same lanes in the `main` view's
//! window), `connections` (the host
//! picker with a saved tailnet host and a saved SSH host),
//! `connections-ssh` (its add form switched to SSH, filled in, after a
//! passing Test connection) and `connections-scan-error` (the host picker
//! over a tailnet scan that failed with a long error), `multi-host` (the
//! main window with the tailnet host "box" online, one of its sessions in a
//! pane of the first tab, and the tailnet host "lab" offline), `spawn-hosts`
//! (the spawn
//! dialog over those hosts, its Target dropdown closed), `settings-hosts`
//! (Settings on the Claude page over those hosts, the host selector showing
//! This PC), `settings-dashboard` (Settings on the Dashboard tab with a keyed
//! provider chosen, its key stored, some spend and a Test result), `settings-linear`
//! (Settings on the Linear tab: on, a saved key, the workspace and its teams
//! and a passing Test), `menu`
//! (the sessions panel's ⋯
//! menu open over the repo rows, with a toast over the panes), `chat` (the
//! Petal pane switched to its chat, a row of each kind, an answer with one
//! stretch open and two closed, and a live answer), `chat-waiting` (that
//! chat while the session waits on two questions the daemon could not read
//! off the screen, its read-only waiting card up) and `summary` (the Petal
//! pane switched to its summary: three lines, the second one open, under a
//! pinned Permission card), `themes-edit` (the theme editor on a duplicate of
//! Nord with its Ground edited) and `themes` (the Themes modal over Settings,
//! over a user theme, a broken file and a file named after a built-in).
//! `settings-sounds` shows Settings on the Notifications tab with the Needs
//! you sound dropdown open, `settings-toast-position` the same tab scrolled
//! to the Toast position picker by a search for it, and `toast` a Needs you card on a permission,
//! with Allow and Deny, and a Finished card, as
//! the app's own toasts draw them. `open-shell` shows the Open a shell
//! dialog with a folder path longer than its field, the caret at its end.
//! `safe-start` shows the prompt a start after a crashed one raises, asking
//! whether to open the two tabs it holds or start without them.
//! `exited` shows the card a stopped session's pane draws over its
//! terminal, "Session exited (code 3)" with Restart, New session… and Remove
//! pane, and `abandoned` the card over a session a daemon restart left
//! behind, "Session abandoned during daemon restart." with a last prompt,
//! Resume and Dismiss, each in the bottom pane of the main view's tab.
//! `empty-main` shows the main area with no tab open, offering Spawn a
//! session and Open shell over the sidebar, and `first-connect` the layout
//! chooser a first connect over active sessions raises, drawn over the bare
//! "No tab open" area a client with no tab list yet shows.
//! `panes-accent` shows a 2x2 grid of four panes with the Theme pane
//! focused, and `panes-accent-chosen` the same grid with the Periwinkle
//! pane focused.
//! `gates` shows the Gates panel over This PC's gates alone, and
//! `gates-hosts` the same panel in a taller window with the tailnet host
//! "box"'s gates in a section under This PC's, each under its host's name.
//! `gates-reserved` shows one host's panel with two builders reserved by
//! measuring runs, the runs held back from one and a queue row waiting for
//! either.
//! `gate-log` shows a gate log tab of a finished, failed run opened at the
//! first of its two failures, its stages, failures and busiest programs
//! beside the log's lines, and `gate-log-find` the same tab with its find
//! bar open on a word several lines in view hold.
//! `update` shows Settings scrolled to its
//! update rows with a ready update in the footer, and `update-notes` the
//! What's new window the footer's button opens over that ready update.
//! `phone-home` shows the phone app's Home in a 390x844 window inside a
//! phone's 62 pt top and 34 pt bottom insets, over one saved host listing
//! two repos: one with a session waiting on a three-option question, which
//! the Needs you tray above the list shows as its one card, the other with
//! a working session and an idle one.
//! `phone-home-sorted` shows the same Home in the Desktop tabs order, "box"
//! listing `host_layouts`: its own layout's tabs, `Relay` (the waiting relay
//! session, then the working one), a tab nobody named (the idle scrollback
//! session, headed by its repo) and `Release` (the other waiting session),
//! as groups, each row naming its repo.
//! `phone-home-hosts` shows the same Home with a second saved host, "lab",
//! listing one repo of fourteen sessions under it, scrolled to its end:
//! "lab"'s header pinned over the list's top, and each row's host chip;
//! both hosts run a release older than the feed's newest, so each header
//! carries its Behind badge.
//! `phone-update-host` shows the phone's Update host page over Settings'
//! Hosts page for "box", a host behind the feed's newest that can update on
//! request: the question, its sessions and Update and Cancel; and
//! `phone-update-host-breaks` the same page whose release check finds a
//! release that ends sessions and breaks the protocol, with both warnings.
//! `phone-home-linear` shows the same Home with its working session titled
//! [`PHONE_TITLE_LINE`]: the row's title leading with the `RT-12` chip
//! behind a dot, the rest of the title after it, and no card raised.
//! `phone-sheet` shows the same Home with the working session's long-press
//! sheet open over a scrim: its label, Stop and Cancel.
//! `phone-session` shows the same Home's working session opened: its
//! page's header with Back, the label, `Working` and the Terminal toggle
//! over its loaded chat: a message, three read calls drawn one per row, an
//! answer with a little Markdown and a Bash call, the composer under them
//! with `Message` in its field and its Keys tray open.
//! `phone-session-sheet` shows that page, no dock open, with the `chat`
//! view's question pending: its prompt sheet raised over a scrim, the
//! desktop's question card in it over the Esc, up and down keys.
//! `phone-session-waiting` shows the page of the session waiting on two
//! questions the daemon could not read off the screen: its sheet raised with
//! the read-only waiting card in it and no keys.
//! `phone-composer-edit` shows the working session's page, no dock open, with
//! [`COMPOSER_EDIT_TEXT`] typed into the composer and its first word held
//! down: the word selected between its two handles and the edit bar (Cut,
//! Copy, Paste, Select All) open above it.
//! `phone-terminal` shows the same Home's idle session as a shell with no
//! agent, opened on its Terminal page: the shell's screen in the live
//! terminal at the phone's width, the key bar under it. The width the
//! terminal sizes its PTY to is logged.
//! `phone-linear` shows that Terminal page with [`PHONE_LINEAR_LINE`]
//! under the shell's screen and its issue identifier tapped: the issue's
//! Linear card raised as a bottom sheet over a scrim, filled with its
//! state, priority, title, project, release, assignee and updated time,
//! over Open in Linear.
//! `plan` shows the Plan tab over a fresh board of three repos, with every
//! kind of card; `plan-empty` that tab on a host with no Linear key, and
//! `plan-error` the board kept after a failed read. `plan-backlog` is the
//! `plan` board with the Backlog column open over a fresh team and a stale
//! one, and a fourth repo with no team. `plan-detail` is the `plan` board
//! with blocked RT-135's detail docked on the right, every section filled and
//! a live session on it; `plan-detail-narrow` the same in a 900 px window,
//! where the detail takes the whole tab. `plan-detail-start` opens RT-143's
//! detail with its Start form open, and `plan-detail-answer` RT-128's with its
//! Answer in a session form open.
//! `phone-linear-title` shows the `phone-session` page with its working
//! session titled [`PHONE_TITLE_LINE`]: the header's title leading with
//! the `RT-12` chip behind a dot, the rest of the title after it,
//! and no card raised.
//! `phone-settings` shows the same Home's Settings button tapped: Settings'
//! header with Back and its title over the category list.
//! `phone-settings-appearance` shows Settings' Appearance page: its header
//! with Back and the title `Appearance`, the theme list with the one in use
//! marked, and the text-size row under them.
//! `phone-settings-keys` shows Settings' Keys page: the key bar's preview,
//! the hint, a row per key, then Add key and Restore defaults.
//! `phone-settings-key-edit` shows that page with the Ctrl+C key's editor
//! open: the header's title `Key` over the key's preview as the bar draws
//! it, the label field, the `Presses` label and the key's one press on two
//! lines (key `c` with its drag handle, then Ctrl lit, Alt, Shift and
//! Remove), Add press and Save, and Remove key.
//! `phone-settings-replies` shows Settings' Quick replies page: each set's
//! name over a row per group, its title over its reply count and a chevron.
//! `phone-settings-reply-group` shows the agent set's `common` group open:
//! the header's title `Group` over its Title row and its five replies.
//! `phone-spawn` shows Home's New tapped over the `phone-home` fixture: the
//! New session page's header with Back over the form on "box"'s relay repo:
//! the Target row, the Runtime chips, the agent's Main fields, the worktree
//! rows with the suggested branch, Advanced closed and Spawn.
//! `phone-spawn-target` shows that page's Target picker over the
//! `phone-home-hosts` fixture's two hosts: the search field over a group
//! per host, "box"'s repos then "lab"'s.
//! `phone-spawn-advanced` shows the form with Advanced open, scrolled to its
//! end: Extra arguments' help over two env rows, the second named as a
//! secret is, so its value is masked, then Add and Spawn.
//! `phone-viewer` shows the `phone-home` fixture's viewer page over a saved
//! Rust file: the header with `Back`, the file's name, its host and its path
//! on that host, over the file's highlighted lines.
//! `phone-viewer-md` shows that page over a saved Markdown file: the header
//! over the file's rendered Markdown.
//! `phone-browser` shows the `phone-home` fixture's host browser over Home on
//! "box"'s checkout: the header with `Back`, the host, the folder's path and
//! `Show hidden`, over the parent row, the folders and then the files of the
//! host's two pages, a hidden folder and file left out.
//! `phone-ipad` shows the `phone-home` fixture in two panes in an iPad's
//! 1180x820 landscape window with no insets: Home's list, its tray and its
//! Settings button in the 320 pt list pane, the working session's row
//! marked, and beside it that session's page (header with no Back, label,
//! `Working`, the Terminal toggle) over its loaded chat and composer.
//! `phone-ipad-portrait` shows the same in an iPad's 820x1180 portrait
//! window inside its 24 pt top and 20 pt bottom insets.
//! `phone-ipad-collapsed` shows `phone-ipad` with Home's list collapsed:
//! the session's page across the whole window, its header leading with
//! `Show list`.
//! `phone-landscape-home` shows the same in an iPhone's 874x402 window on
//! its side, inside its 21 pt bottom inset and 62 pt side insets.
//! `phone-landscape-terminal` shows that session's Terminal page there after
//! its Terminal toggle: the terminal filling the screen with no header, the
//! key bar carrying Back and `Working`.
//! The PNG goes to
//! `.tmp/shots/<view>.png` under the repo root unless `<out.png>` is given;
//! the window's layout file is kept beside it in `.ui/` and cleared on every
//! run.

mod accounts;
mod capture;
mod chat;
mod consts;
mod costs;
mod daemon;
mod dashboard;
mod dispatch;
mod drive;
mod fakes;
mod fixture;
mod gate_log;
mod gates;
mod phone;
mod phone_data;
mod plan;
mod remote;
mod repo_data;
mod rows;
mod settings;
mod shot;
mod start;
/// The fixture is parsed before the window opens, so a change to the wire
/// shape fails here rather than in a PNG nobody looks at.
#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests;
mod texts;
mod toast;
mod view;
/// Clicking the cloaked window, reading its pixels and writing them as a PNG.
#[cfg(windows)]
mod win32;
/// The shot drives and reads a Win32 window.
#[cfg(not(windows))]
#[path = "win32_stub.rs"]
mod win32;

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use gpui::App;
use rustling_tulip_native::Assets;

use crate::shot::Shot;
use crate::start::start;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::WARN)
        .init();
    let shot = Shot::from_args(std::env::args().skip(1))?;
    shot.prepare()?;
    let outcome: Rc<RefCell<Option<Result<()>>>> = Rc::new(RefCell::new(None));
    let slot = Rc::clone(&outcome);
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            if let Err(err) = start(shot, Rc::clone(&slot), cx) {
                *slot.borrow_mut() = Some(Err(err));
                cx.quit();
            }
        });
    outcome
        .take()
        .unwrap_or_else(|| Err(anyhow!("the app quit before the shot was taken")))
}
