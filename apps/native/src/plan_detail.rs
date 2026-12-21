//! The Plan tab's docked issue detail: which issue is selected, the one
//! request out for it, the detail that answered it with its Markdown parsed
//! once, and what each section of the pane has to show. Plain Rust with unit
//! tests; [`crate::plan_view`]'s `detail` module only renders it.

use chrono::{DateTime, Utc};
use protocol::{PlanColumn, PlanIssue, PlanIssueDetail, PlanIssueRef};

use crate::links::IssueContext;
use crate::md_blocks;
use crate::viewer_md_view::{MdDoc, prepare_issue_text};

/// The pane's width, in px, until a drag saves another.
pub(crate) const DEFAULT_WIDTH: f32 = 440.0;
/// The pane's least width, in px.
pub(crate) const MIN_WIDTH: f32 = 320.0;
/// How many comments the pane shows, the newest ones.
pub(crate) const COMMENTS_SHOWN: usize = 10;
/// What every detail request's id starts with, so an answer to a dropped one
/// is still known as this pane's.
const REQUEST_PREFIX: &str = "plan-detail-";

/// The width a pane saved at `saved` draws at in a tab `tab` px wide: at most
/// half the tab and never under [`MIN_WIDTH`].
pub(crate) fn pane_width(saved: Option<f32>, tab: f32) -> f32 {
    saved.unwrap_or(DEFAULT_WIDTH).min(tab / 2.0).max(MIN_WIDTH)
}

/// Whether a tab `tab` px wide has no room for the pane beside a board that
/// needs `board` px, so the pane takes the whole tab.
pub(crate) fn fills_tab(tab: f32, board: f32) -> bool {
    tab < MIN_WIDTH + board
}

/// One Markdown text of the pane, ready to draw.
#[derive(Debug)]
pub(crate) enum Prose {
    Rendered(MdDoc),
    /// A text over the render cap, drawn as it is written.
    Plain(String),
}

impl Prose {
    fn new(source: &str, issues: &IssueContext) -> Self {
        if md_blocks::renders(source.len()) {
            Self::Rendered(prepare_issue_text(source, issues))
        } else {
            Self::Plain(source.to_owned())
        }
    }
}

/// One comment the pane shows.
#[derive(Debug)]
pub(crate) struct HeldComment {
    pub(crate) author: String,
    pub(crate) created_at: DateTime<Utc>,
    pub(crate) body: Prose,
}

/// An issue's detail as the pane holds it, its Markdown parsed when it
/// arrived.
#[derive(Debug)]
pub(crate) struct HeldDetail {
    pub(crate) issue: PlanIssue,
    /// The description, unless it is only white space.
    pub(crate) description: Option<Prose>,
    pub(crate) children: Vec<PlanIssueRef>,
    /// The newest comments, newest first.
    pub(crate) comments: Vec<HeldComment>,
    /// How many comments the issue has.
    pub(crate) comment_count: usize,
    /// The issue's project's name from the detail, for a project the board
    /// does not list.
    pub(crate) project_name: Option<String>,
}

impl HeldDetail {
    /// `detail` with its identifiers of `issues`' teams made issue links.
    pub(crate) fn new(detail: PlanIssueDetail, issues: &IssueContext) -> Self {
        let comment_count = detail.comments.len();
        // The daemon lists the newest comment last.
        let newest = detail.comments.into_iter().rev().take(COMMENTS_SHOWN);
        Self {
            issue: detail.issue,
            description: (!detail.description.trim().is_empty())
                .then(|| Prose::new(&detail.description, issues)),
            children: detail.children,
            comments: newest
                .map(|comment| HeldComment {
                    author: comment.author.unwrap_or_else(|| "Unknown".to_owned()),
                    created_at: comment.created_at,
                    body: Prose::new(&comment.body, issues),
                })
                .collect(),
            comment_count,
            project_name: detail.project_name,
        }
    }

    /// Whether the issue has more comments than the pane shows.
    pub(crate) fn more_comments(&self) -> bool {
        self.comment_count > self.comments.len()
    }

    /// "{done} of {n} done" for the sub-issues; `None` without any.
    pub(crate) fn children_done(&self) -> Option<String> {
        let done = |child: &&PlanIssueRef| child.column == Some(PlanColumn::Done);
        (!self.children.is_empty()).then(|| {
            format!(
                "{} of {} done",
                self.children.iter().filter(done).count(),
                self.children.len()
            )
        })
    }

    /// What the issue waits on; `None` when nothing says.
    pub(crate) fn waits(&self) -> Option<Waits<'_>> {
        let wait = self.issue.waits_on.as_ref()?;
        let note = wait.note.as_deref().map(str::trim);
        let waits = Waits {
            blockers: &wait.blockers,
            note: note.filter(|note| !note.is_empty()),
            noted_at: wait.noted_at,
        };
        (!waits.blockers.is_empty() || waits.note.is_some()).then_some(waits)
    }
}

/// The Blocked section: the issues that block this one, then its waiting note.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Waits<'a> {
    pub(crate) blockers: &'a [PlanIssueRef],
    pub(crate) note: Option<&'a str>,
    pub(crate) noted_at: Option<DateTime<Utc>>,
}

/// The selected issue, its request and its detail, in memory only.
#[derive(Debug, Default)]
pub(crate) struct PlanDetailUi {
    selected: Option<String>,
    /// The id of the request in flight.
    pending: Option<String>,
    /// Whether the selected issue was asked for on this connection.
    asked: bool,
    /// Whether the last board was read, and not a problem or a failed first
    /// read.
    board_read: bool,
    /// Whether a board that was not read came since the last ask over one
    /// that was.
    missed: bool,
    /// The latest change of the issue an ask or an answer covers.
    covered: Option<DateTime<Utc>>,
    held: Option<HeldDetail>,
    /// Why the last request failed.
    error: Option<String>,
}

impl PlanDetailUi {
    /// The selected issue's identifier, while the pane is open.
    pub(crate) fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// The detail held for the selected issue.
    pub(crate) fn held(&self) -> Option<&HeldDetail> {
        self.held.as_ref()
    }

    /// Why the last request failed, until another goes out.
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Selects `identifier`, dropping what was held and asked for another;
    /// returns whether it was not selected already.
    pub(crate) fn select(&mut self, identifier: &str) -> bool {
        if self.selected() == Some(identifier) {
            return false;
        }
        *self = Self {
            selected: Some(identifier.to_owned()),
            ..Self::default()
        };
        true
    }

    /// Drops the selection with all it held; returns whether there was one.
    pub(crate) fn close(&mut self) -> bool {
        std::mem::take(self).selected.is_some()
    }

    /// Drops the request and the detail as the daemon's connection goes; the
    /// selection stays, to be asked for again.
    pub(crate) fn forget(&mut self) {
        let selected = self.selected.take();
        *self = Self {
            selected,
            ..Self::default()
        };
    }

    /// Notes whether the board now held was `read`.
    pub(crate) fn note_board(&mut self, read: bool) {
        self.board_read = read;
        self.missed |= !read;
    }

    /// The identifier to ask for now, when the board says the issue last
    /// changed at `updated_at`: the selected one while no request is out, once,
    /// again after a later change than an ask or an answer covers, and once
    /// more when a board is read after one that was not and nothing is held.
    pub(crate) fn due(&self, updated_at: Option<DateTime<Utc>>) -> Option<&str> {
        let recovered = self.board_read && self.missed && self.held.is_none();
        let due = self.pending.is_none() && (!self.asked || recovered || updated_at > self.covered);
        self.selected().filter(|_| due)
    }

    /// Notes a request for the issue as changed at `updated_at`; returns its
    /// new id.
    pub(crate) fn ask(&mut self, updated_at: Option<DateTime<Utc>>) -> String {
        let id = format!("{REQUEST_PREFIX}{}", crate::new_request_id());
        self.pending = Some(id.clone());
        self.asked = true;
        self.missed = !self.board_read;
        self.covered = self.covered.max(updated_at);
        self.error = None;
        id
    }

    /// Ends request `id`, answered; returns whether it was the one in flight.
    pub(crate) fn answered(&mut self, id: &str) -> bool {
        let waited = self.pending.as_deref() == Some(id);
        if waited {
            self.pending = None;
        }
        waited
    }

    /// Holds `detail`, the answer to the last request.
    pub(crate) fn hold(&mut self, detail: HeldDetail) {
        self.covered = self.covered.max(detail.issue.updated_at);
        self.held = Some(detail);
    }

    /// Ends request `id`, refused with `message`, which shows only when it was
    /// the one in flight; returns whether it was one of this pane's.
    pub(crate) fn refused(&mut self, id: &str, message: &str) -> bool {
        if self.answered(id) {
            self.error = Some(message.to_owned());
        }
        id.starts_with(REQUEST_PREFIX)
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use chrono::TimeDelta;
    use serde_json::{Value, json};

    use super::*;

    fn at(minutes: i64) -> Option<DateTime<Utc>> {
        let start = "2026-11-18T09:30:00Z".parse::<DateTime<Utc>>().ok();
        start.map(|start| start + TimeDelta::minutes(minutes))
    }

    /// A held detail of RT-1 with `issue`'s and `detail`'s fields over the empty
    /// ones.
    fn held(issue: &Value, detail: &Value) -> HeldDetail {
        let mut value = json!({
            "issue": {
                "identifier": "RT-1", "title": "", "url": "", "team_key": "RT", "column": "todo",
            },
            "description": "",
            "fetched_at": "2026-11-18T09:30:00Z",
        });
        for (name, field) in issue.as_object().expect("issue fields") {
            value["issue"][name.as_str()] = field.clone();
        }
        for (name, field) in detail.as_object().expect("detail fields") {
            value[name.as_str()] = field.clone();
        }
        let detail = serde_json::from_value(value).expect("a detail");
        HeldDetail::new(detail, &IssueContext::default())
    }

    #[test]
    fn the_width_stays_between_the_least_and_half_the_tab() {
        for (saved, tab, width) in [
            (None, 1600.0, 440.0),
            (Some(500.0), 1600.0, 500.0),
            (Some(100.0), 1600.0, 320.0),
            (Some(-5.0), 1600.0, 320.0),
            (Some(5000.0), 1600.0, 800.0),
            (None, 800.0, 400.0),
            (Some(500.0), 500.0, 320.0),
        ] {
            let drawn = pane_width(saved, tab);
            assert!((drawn - width).abs() < 0.01, "{saved:?} in {tab}: {drawn}");
        }
        assert!(fills_tab(1177.0, 858.0));
        assert!(!fills_tab(1178.0, 858.0));
    }

    #[test]
    fn an_empty_detail_has_no_section() {
        let empty = held(&json!({}), &json!({ "description": " \n\t" }));
        assert!(empty.description.is_none(), "white space is none");
        assert_eq!(empty.children_done(), None);
        assert_eq!(empty.waits(), None);
        assert!(empty.comments.is_empty() && !empty.more_comments());
        let blank = json!({ "waits_on": { "blockers": [], "note": "  " } });
        assert_eq!(held(&blank, &json!({})).waits(), None);
    }

    #[test]
    fn a_section_shows_with_its_content() {
        let blocker = json!({ "identifier": "RT-2", "title": "Board read" });
        let issue = json!({ "waits_on": { "blockers": [blocker] } });
        let full = held(
            &issue,
            &json!({
                "description": "Words",
                "children": [
                    { "identifier": "RT-3", "title": "", "column": "done" },
                    { "identifier": "RT-4", "title": "", "column": "doing" },
                    { "identifier": "RT-5", "title": "" },
                ],
            }),
        );
        assert!(matches!(full.description, Some(Prose::Rendered(_))));
        assert_eq!(full.children_done().as_deref(), Some("1 of 3 done"));
        let waits = full.waits().expect("a blocker");
        assert_eq!((waits.blockers.len(), waits.note), (1, None));
        let note = json!({ "waits_on": { "note": " the design " } });
        let noted = held(&note, &json!({}));
        assert_eq!(noted.waits().expect("a note").note, Some("the design"));
    }

    #[test]
    fn the_newest_ten_comments_show_newest_first() {
        let comments: Vec<Value> = (0..11)
            .map(|n| json!({ "body": "b", "author": n.to_string(), "created_at": at(n) }))
            .collect();
        let ten = held(&json!({}), &json!({ "comments": &comments[..10] }));
        assert!(!ten.more_comments());
        let eleven = held(&json!({}), &json!({ "comments": comments }));
        let authors: Vec<&str> = eleven.comments.iter().map(|c| c.author.as_str()).collect();
        assert_eq!(authors, ["10", "9", "8", "7", "6", "5", "4", "3", "2", "1"]);
        assert!(eleven.more_comments());
        assert_eq!(eleven.comment_count, 11);
    }

    #[test]
    fn a_text_over_the_render_cap_stays_plain() {
        let long = "a ".repeat(md_blocks::RENDER_CAP);
        let held = held(&json!({}), &json!({ "description": long }));
        assert!(matches!(held.description, Some(Prose::Plain(_))));
    }

    #[test]
    fn an_issue_is_due_once_and_after_each_later_change() {
        let mut ui = PlanDetailUi::default();
        assert_eq!(ui.due(at(0)), None, "nothing is selected");
        assert!(ui.select("RT-1"));
        assert!(!ui.select("RT-1"));
        assert_eq!(ui.due(None), Some("RT-1"));
        let id = ui.ask(at(0));
        assert_eq!(ui.due(at(9)), None, "one is in flight");
        assert!(ui.answered(&id));
        ui.hold(held(&json!({ "updated_at": at(2) }), &json!({})));
        assert_eq!(ui.due(at(2)), None);
        assert_eq!(ui.due(None), None, "an issue that left the board");
        assert_eq!(ui.due(at(3)), Some("RT-1"));
        let id = ui.ask(at(3));
        assert!(ui.refused(&id, "timed out"));
        assert!(ui.held().is_some(), "still held");
        assert_eq!(ui.error(), Some("timed out"));
        assert_eq!(ui.due(at(3)), None, "that change was asked for");
        ui.forget();
        assert_eq!((ui.error(), ui.held().is_some()), (None, false));
        assert_eq!(ui.due(at(3)), Some("RT-1"), "asked for again");
    }

    #[test]
    fn a_dropped_requests_refusal_is_the_panes_but_shows_nothing() {
        let mut ui = PlanDetailUi::default();
        ui.select("RT-1");
        let old = ui.ask(None);
        ui.select("RT-2");
        ui.ask(None);
        assert!(!ui.answered(&old));
        assert!(ui.refused(&old, "timed out"));
        assert_eq!(ui.error(), None);
        assert!(!ui.refused("another-request", "timed out"));
        assert!(ui.close());
        assert!(!ui.close());
    }
}
