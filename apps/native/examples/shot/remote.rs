//! The saved remote hosts and repos the multi-host and phone shots start from.

use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use protocol::{DaemonMessage, SessionSnapshot};
use serde_json::{Value, json};

use crate::consts::{BOX_SESSION, LAB_SESSIONS, PHONE_TERMINAL_SESSION, PHONE_WAITING_SESSION};
use crate::fixture::parse_message;
use crate::rows::{Row, member};
use crate::view::View;

/// The repo the `multi-host` shot's "box" lists, and its one session.
const BOX_REPO: &str = "relay";

const BOX_REPO_PATH: &str = r"D:\src\relay";

/// The title the `phone-linear-title` shot gives its session, whose host
/// knows the team RT.
const PHONE_TITLE_LINE: &str = "RT-12 Fix the login loop";

/// What the `multi-host` shot's "box" lists: one repo and its session, in
/// the `update-host` shot a second, idle one, and in the `host-rebind` shot
/// two more, so its dialog counts three active sessions.
pub(super) struct RemoteFixture {
    pub(super) repos: DaemonMessage,
    pub(super) sessions: Vec<SessionSnapshot>,
}

impl RemoteFixture {
    pub(super) fn build(view: View, now: DateTime<Utc>) -> Result<Self> {
        if view.is_phone() {
            return Self::phone_home(view, now);
        }
        let repos = parse_message(json!({
            "type": "repos",
            "repos": [
                { "id": BOX_REPO, "name": BOX_REPO, "path": BOX_REPO_PATH, "default_branch": "main" },
            ],
        }))
        .context("the box fixture's repos")?;
        let session = Row {
            id: BOX_SESSION,
            label: "Relay soak test",
            status: "working",
            members: json!([member(BOX_REPO, "main", BOX_REPO_PATH)]),
            minutes: 3,
            extra: json!({}),
        }
        .snapshot(now)?;
        let mut sessions = vec![session];
        if matches!(
            view,
            View::UpdateHost | View::UpdateHostBreaks | View::HostRebind
        ) {
            sessions.push(
                Row {
                    id: "b-docs",
                    label: "Docs pass",
                    status: "idle",
                    members: json!([member(BOX_REPO, "main", BOX_REPO_PATH)]),
                    minutes: 12,
                    extra: json!({}),
                }
                .snapshot(now)?,
            );
        }
        if view == View::HostRebind {
            sessions.push(
                Row {
                    id: "b-tests",
                    label: "Test sweep",
                    status: "working",
                    members: json!([member(BOX_REPO, "main", BOX_REPO_PATH)]),
                    minutes: 7,
                    extra: json!({}),
                }
                .snapshot(now)?,
            );
        }
        Ok(Self { repos, sessions })
    }

    /// The label the `phone-home` fixture's working session carries: the
    /// `phone-linear-title` and `phone-home-linear` shots title it after an
    /// issue its host knows.
    fn phone_working_label(view: View) -> &'static str {
        if matches!(view, View::PhoneLinearTitle | View::PhoneHomeLinear) {
            PHONE_TITLE_LINE
        } else {
            "Service worker cache"
        }
    }

    /// The snapshot fields of the `phone-home` fixture's two waiting
    /// sessions: the one question, then the two-question prompt.
    fn phone_prompts() -> (Value, Value) {
        let question = json!({
            "pending_input": {
                "kind": "question",
                "questions": [{
                    "question": "Keep the newest copy or merge both?",
                    "header": "Migration",
                    "options": ["Keep newest", "Merge both", "Stop"],
                    "option_descriptions": [
                        "Drop every older copy and keep the newest migration.",
                        "Keep both copies and merge their steps into one file.",
                        "Stop the migration and leave the schema as it stands.",
                    ],
                    "multi_select": false,
                }],
            },
        });
        let plan = json!({
            "pending_input": {
                "kind": "question",
                "questions": [
                    {
                        "question": "Which release does the phone app ride?",
                        "header": "Release",
                        "options": ["vNext", "Hold"],
                        "multi_select": false,
                    },
                    {
                        "question": "Which checks gate it?",
                        "header": "Checks",
                        "options": ["fmt and clippy", "the full suite"],
                        "multi_select": true,
                    },
                ],
            },
        });
        (question, plan)
    }

    /// What the `phone-home` shot's "box" lists: two repos, the first with
    /// two sessions waiting, the longest waiting on a question whose three
    /// answers each carry a description and the other on a two-question
    /// prompt, the second with a working session, one idle with background
    /// work still running and an idle one, which the `phone-terminal` view
    /// lists as a shell with no agent.
    fn phone_home(view: View, now: DateTime<Utc>) -> Result<Self> {
        let repos = parse_message(json!({
            "type": "repos",
            "repos": [
                { "id": BOX_REPO, "name": BOX_REPO, "path": BOX_REPO_PATH, "default_branch": "main" },
                { "id": PHONE_REPO, "name": PHONE_REPO, "path": PHONE_REPO_PATH, "default_branch": "main" },
            ],
        }))
        .context("the phone-home fixture's repos")?;
        let in_repo = |repo: &str, path: &str| json!([member(repo, "main", path)]);
        let (question, plan) = Self::phone_prompts();
        let rows = [
            (
                BOX_SESSION,
                "Relay soak test",
                "awaiting_input",
                in_repo(BOX_REPO, BOX_REPO_PATH),
                2,
                question,
            ),
            (
                PHONE_WAITING_SESSION,
                "Release plan check",
                "awaiting_input",
                in_repo(BOX_REPO, BOX_REPO_PATH),
                1,
                plan,
            ),
            (
                "b-pwa",
                Self::phone_working_label(view),
                "working",
                in_repo(PHONE_REPO, PHONE_REPO_PATH),
                4,
                json!({}),
            ),
            (
                "b-index",
                "Nightly index build",
                "idle",
                in_repo(PHONE_REPO, PHONE_REPO_PATH),
                9,
                json!({ "background": true }),
            ),
            (
                PHONE_TERMINAL_SESSION,
                "Scrollback trim",
                "idle",
                in_repo(PHONE_REPO, PHONE_REPO_PATH),
                40,
                if matches!(view, View::PhoneTerminal | View::PhoneLinear) {
                    json!({ "agent": null })
                } else {
                    json!({})
                },
            ),
        ];
        let sessions = rows
            .into_iter()
            .map(|(id, label, status, members, minutes, extra)| {
                Row {
                    id,
                    label,
                    status,
                    members,
                    minutes,
                    extra,
                }
                .snapshot(now)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { repos, sessions })
    }

    /// What the `phone-home-hosts` shot's "lab" lists: one repo and its
    /// [`LAB_SESSIONS`], the first working and the rest idle, enough rows
    /// that Home's list scrolls far past "lab"'s header.
    pub(super) fn phone_lab(now: DateTime<Utc>) -> Result<Self> {
        let repos = parse_message(json!({
            "type": "repos",
            "repos": [
                { "id": LAB_REPO, "name": LAB_REPO, "path": LAB_REPO_PATH, "default_branch": "main" },
            ],
        }))
        .context("the phone-home-hosts fixture's repos")?;
        let sessions = LAB_SESSIONS
            .iter()
            .zip(0..)
            .map(|(&(id, label), at)| {
                Row {
                    id,
                    label,
                    status: if at == 0 { "working" } else { "idle" },
                    members: json!([member(LAB_REPO, "main", LAB_REPO_PATH)]),
                    minutes: 3 + at,
                    extra: json!({}),
                }
                .snapshot(now)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { repos, sessions })
    }
}

/// The repo the `phone-home-hosts` shot's "lab" lists.
const LAB_REPO: &str = "tower";

const LAB_REPO_PATH: &str = r"D:\src\tower";

/// The second repo the `phone-home` shot's "box" lists.
const PHONE_REPO: &str = "harbour";

const PHONE_REPO_PATH: &str = r"D:\src\harbour";
