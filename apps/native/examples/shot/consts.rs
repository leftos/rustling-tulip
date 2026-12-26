//! Constants shared by more than one of the shot's modules.

use std::time::Duration;

pub(super) const PHONE_INSET_BOTTOM: f32 = 34.0;

/// The folder under the shot's temp dir the phone shots' fetched copies
/// sit in.
pub(super) const SHOT_PHONE_COPIES: &str = "copies";

/// The working session whose sheet the `phone-sheet` shot opens, and
/// whose page the `phone-session` shot shows.
pub(super) const PHONE_SHEET_SESSION: &str = "b-pwa";
/// The `phone-home` shot's session on "box" waiting on two questions, whose
/// page the `phone-session-waiting` shot shows.
pub(super) const PHONE_WAITING_SESSION: &str = "b-plans";

/// The session the `phone-terminal` shot opens on its Terminal page: Home's
/// idle session, listed as a shell with no agent in that view.
pub(super) const PHONE_TERMINAL_SESSION: &str = "b-trim";

/// How long the window gets to draw the fixture before the view is driven.
pub(super) const LOAD_WAIT: Duration = Duration::from_millis(1500);

/// How long the view gets to answer the input that reaches it.
pub(super) const DRIVE_WAIT: Duration = Duration::from_millis(1000);

/// The Dashboard tab the `dashboard` shot's open makes.
pub(super) const DASHBOARD_TAB: &str = "t-dashboard";

pub(super) const TULIP: &str = "rustling-tulip";

pub(super) const YAAT: &str = "yaat";

pub(super) const WORKSPACE: &str = "flight-deck";

pub(super) const TULIP_PATH: &str = r"D:\src\rustling-tulip";

/// The dispatch run the `dispatch` shot shows, and the pane following it.
pub(super) const SHOT_RUN: &str = "r-shot";

pub(super) const SHOT_RUN_PANE: &str = "p-run";

/// The subagent the `subagents` shot follows, and the pane following it.
pub(super) const SHOT_SUBAGENT: &str = "a1c0ffee";

pub(super) const SHOT_SUBAGENT_PANE: &str = "p-sub";

pub(super) const YAAT_PATH: &str = r"D:\src\yaat";

pub(super) const DECK_SERVER: &str = "deck-server";

pub(super) const DECK_CLIENT: &str = "deck-client";

pub(super) const DECK_SERVER_PATH: &str = r"D:\src\flight-deck\deck-server";

pub(super) const DECK_CLIENT_PATH: &str = r"D:\src\flight-deck\deck-client";

pub(super) const PETAL_TREE: &str = r"D:\worktrees\wt.feat-petal-footer\rustling-tulip";

pub(super) const PETAL_BRANCH: &str = "feat/petal-footer";

pub(super) const DIFF_TAB: &str = "t-diff";

pub(super) const DIFF_PATH: &str = "apps/native/src/footer.rs";

/// The `diff-wrap` shot's file, whose snapshot has two long lines.
pub(super) const DIFF_WRAP_PATH: &str = "apps/native/src/footer_hint.rs";

pub(super) const VIEWER_TAB: &str = "t-viewer";

/// The `summary` shot's line drawn open: the second of its three.
pub(super) const SUMMARY_OPEN_LINE: &str = "t1";

/// The stretch the `chat` shot's finished answer draws open, with a closed
/// stretch nested in it and another closed beside it.
pub(super) const CHAT_OPEN_STRETCH: &str = "pills";

/// The prompt id the `chat-model-picker` shot's card answers.
pub(super) const MODEL_PICKER_PROMPT: &str = "model-1";

/// The prompt id the `chat-btw` shot's card closes.
pub(super) const BTW_PROMPT: &str = "btw-1";

/// The tailnet host the `connections` shots have saved, not yet paired.
pub(super) const SHOT_TAILNET_HOST: &str = "box.tail1234.ts.net";

/// The tailnet host the `multi-host` shot has saved and cannot reach.
pub(super) const SHOT_LAB_HOST: &str = "lab.tail1234.ts.net";

pub(super) const BOX_SESSION: &str = "b-relay";

/// The issue the `phone-linear` shot's card shows.
pub(super) const PHONE_LINEAR_ISSUE: &str = "RT-12";

/// The title of [`PHONE_LINEAR_ISSUE`]'s copy.
pub(super) const PHONE_LINEAR_TITLE: &str = "Phone card as a bottom sheet";

/// The stand-in installer the `update` shot's ready update holds open,
/// beside the layout file.
pub(super) const SHOT_INSTALLER: &str = "rustling-tulip-0.99.0-setup.exe";

/// The notes every update shot's offer and changelog answer carry.
pub(super) const SHOT_NOTES: &str = "## v0.99.0\n\n### Added\n\n- A What's new button on the update notices shows what changed since the version you had.\n\n### Fixed\n\n- Remote hosts keep their own cleanup and launch notices across a reconnect.";

/// The `exited` shot's session: stopped with its child's exit code, in the
/// tulip tab's bottom pane.
pub(super) const SHOT_EXITED: &str = "s-exited";

/// The `abandoned` shot's session: stopped and abandoned by a daemon
/// restart, with the prompt it was running, in that same pane.
pub(super) const SHOT_ABANDONED: &str = "s-abandoned";

/// The tulip tab's bottom pane, which both stopped sessions take.
pub(super) const SHOT_STOPPED_PANE: &str = "p2";

/// The conversation `s-petal` runs, which dispatched the `dispatch` shot's
/// followed run.
pub(super) const SHOT_PETAL_CONVERSATION: &str = "c-petal";

/// The sessions the `phone-home-hosts` shot's "lab" lists, as their ids and
/// labels.
pub(super) const LAB_SESSIONS: [(&str, &str); 14] = [
    ("l-approach", "Approach sequencing"),
    ("l-arrivals", "Arrival board refresh"),
    ("l-atis", "ATIS text parser"),
    ("l-coords", "Coordinate grid fixes"),
    ("l-depart", "Departure slot planner"),
    ("l-flow", "Flow control limits"),
    ("l-gates", "Gate assignment rules"),
    ("l-handoff", "Sector handoff timing"),
    ("l-holds", "Holding pattern drawing"),
    ("l-metar", "METAR decoder update"),
    ("l-notam", "NOTAM feed retry"),
    ("l-radar", "Radar sweep smoothing"),
    ("l-runway", "Runway config switch"),
    ("l-squawk", "Squawk code allocator"),
];

/// The Linear issue the `main` shot's issue session names.
pub(super) const SHOT_ISSUE: &str = "RT-139";
