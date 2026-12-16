//! The Dashboard's By repo lanes, as plain data: one lane per repo or
//! workspace with a listed session, in the sidebar's order, with its live and
//! total counts, the two-hour bars of its sessions and dispatch runs, and its
//! caption, and a repo lane's plan strip; then the No live agent table of the containers with none, and,
//! while `Show all lanes` is on, a faded lane for each of those too.

use protocol::ActivitySegment;

use crate::activity_track::{Track, TrackWindow, lane_caption};
use crate::dashboard::GroupKind;
use crate::dashboard_rows::RowCells;
use crate::plan::{PlanStatus, PlanStore};
use crate::sidebar::ContainerKind;

/// The `Show all lanes` button's label.
pub const SHOW_ALL_LANES: &str = "Show all lanes";
/// The table of containers with no listed session.
pub const NO_LIVE_HEADING: &str = "No live agent";
/// A waiting lane row's now line: the Need you column above answers it.
pub const ANSWER_IN_NEED_YOU: &str = "Answer in Need you above";
/// The plan strip's button.
pub(crate) const OPEN_PLAN: &str = "Open plan";
/// The hours a lane's chart covers, up to now.
pub(crate) const LANE_HOURS: u32 = 2;

/// Below this view width, in px, a lane's plan strip shows one issue.
const ALL_NEXT_UP_FROM: f32 = 850.0;
/// Below this view width, in px, it shows none.
const ONE_NEXT_UP_FROM: f32 = 760.0;

/// A To do issue a lane's plan strip names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextIssue {
    pub identifier: String,
    pub title: String,
    /// Linear's number: 1 is Urgent, 2 to 4 High to Low, 0 none.
    pub priority: u8,
}

/// What a repo lane says of the repo's plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanePlan {
    pub repo_id: String,
    /// The repo's To do issues, the named ones included.
    pub todo: usize,
    /// The first few of them, in board order.
    pub next_up: Vec<NextIssue>,
    /// How many there are past `next_up`.
    pub more: usize,
}

impl LanePlan {
    /// `repo_id`'s plan on `store`'s board; `None` for a repo with no team
    /// and while the store has no good board.
    pub(crate) fn of(store: &PlanStore, repo_id: &str) -> Option<Self> {
        if matches!(store.status(), PlanStatus::Loading | PlanStatus::Problem(_)) {
            return None;
        }
        let summary = store.repo_summary(repo_id)?;
        Some(Self {
            repo_id: repo_id.to_owned(),
            todo: summary.todo,
            next_up: summary
                .next_up
                .into_iter()
                .map(|issue| NextIssue {
                    identifier: issue.identifier.clone(),
                    title: issue.title.clone(),
                    priority: issue.priority,
                })
                .collect(),
            more: summary.more,
        })
    }

    /// The strip's count: `To do 5`.
    #[must_use]
    pub fn todo_text(&self) -> String {
        format!("To do {}", self.todo)
    }

    /// The issues a view `width` px wide has room to name.
    pub(crate) fn shown(&self, width: f32) -> &[NextIssue] {
        let room = if width >= ALL_NEXT_UP_FROM {
            self.next_up.len()
        } else {
            usize::from(width >= ONE_NEXT_UP_FROM)
        };
        &self.next_up[..room.min(self.next_up.len())]
    }

    /// What follows `shown` named issues: `+2 more`, counting every To do
    /// issue left out; `None` when none is named or none is left out.
    pub(crate) fn more_text(&self, shown: usize) -> Option<String> {
        let left_out = self.more + self.next_up.len().saturating_sub(shown);
        (shown > 0 && left_out > 0).then(|| format!("+{left_out} more"))
    }
}

/// One bar of a lane's chart: a session's or a dispatch run's two hours.
#[derive(Debug, Clone, PartialEq)]
pub struct LaneBar {
    /// The track's key: `session-<id>`, or the nested row's `dispatch:<run>`.
    pub key: String,
    /// A session's issue key, else its label; a dispatch run's title.
    pub label: String,
    /// True for a dispatch run's bar.
    pub dispatch: bool,
    /// The bar's runs; `None` while no record of it is held.
    pub track: Option<Track>,
}

/// One lane: a repo or workspace and its listed sessions.
#[derive(Debug, Clone, PartialEq)]
pub struct Lane<R = RowCells> {
    /// The sidebar container's key.
    pub key: String,
    pub name: String,
    /// The colour the sidebar draws its first session in; `None` for a
    /// container with no session leaf.
    pub swatch: Option<u32>,
    /// Its listed sessions that are working, asking or idle.
    pub live: usize,
    /// Every listed session it holds.
    pub total: usize,
    /// A container with no listed session, shown by `Show all lanes`.
    pub faded: bool,
    pub bars: Vec<LaneBar>,
    /// `None` while no bar of the lane has a record, as a row's Last 2 h
    /// cell stays empty then.
    pub caption: Option<String>,
    /// `None` for anything but a repo of This PC with a Linear team, and
    /// while there is no good board.
    pub plan: Option<LanePlan>,
    /// Its sessions' rows, in the sidebar's order.
    pub rows: Vec<R>,
}

impl<R> Lane<R> {
    /// The lane head's counts: `2 live · 3 sessions`.
    #[must_use]
    pub fn counts(&self) -> String {
        let noun = if self.total == 1 {
            "session"
        } else {
            "sessions"
        };
        format!("{} live · {} {noun}", self.live, self.total)
    }
}

/// One row of the No live agent table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoLiveRow {
    /// The sidebar container's key.
    pub key: String,
    pub name: String,
}

/// The By repo view's lanes and its No live agent table.
#[derive(Debug, Clone, PartialEq)]
pub struct Lanes<R = RowCells> {
    pub lanes: Vec<Lane<R>>,
    pub no_live: Vec<NoLiveRow>,
}

impl<R> Lanes<R> {
    /// How many lanes hold a live session.
    #[must_use]
    pub fn live_lanes(&self) -> usize {
        self.lanes.iter().filter(|lane| lane.live > 0).count()
    }

    /// The lanes' heading: `Lanes · 2 with a live agent`.
    #[must_use]
    pub fn heading(&self) -> String {
        format!("Lanes · {} with a live agent", self.live_lanes())
    }
}

/// A sidebar container as the lanes read it, in the sidebar's order.
pub(crate) struct LaneSource<R> {
    pub(crate) key: String,
    pub(crate) name: String,
    pub(crate) kind: ContainerKind,
    pub(crate) swatch: Option<u32>,
    pub(crate) plan: Option<LanePlan>,
    pub(crate) sessions: Vec<LaneSession<R>>,
}

/// One listed session of a container: its row, its group, and its bars (its
/// own, then its dispatch runs').
pub(crate) struct LaneSession<R> {
    pub(crate) row: R,
    pub(crate) kind: GroupKind,
    pub(crate) bars: Vec<LaneBar>,
}

/// Whether a session in `kind` counts as live: anything but finished or
/// ended.
fn is_live(kind: GroupKind) -> bool {
    kind != GroupKind::Done
}

/// Whether a container without a listed session belongs in the No live agent
/// table: a repo or a workspace, not a plain shell, folder or detached row.
fn is_listable(kind: ContainerKind) -> bool {
    matches!(kind, ContainerKind::Repo | ContainerKind::Workspace)
}

/// The lanes over `sources`: a lane for each container with a listed
/// session, a table row for each repo or workspace without, and with
/// `show_all` a faded lane for each of those after the others, captioned
/// over `idle_window`. A lane's caption reads in its bars' own window.
pub(crate) fn lanes<R>(
    sources: Vec<LaneSource<R>>,
    show_all: bool,
    idle_window: TrackWindow,
) -> Lanes<R> {
    let mut drawn = Vec::new();
    let mut idle = Vec::new();
    for source in sources {
        if !source.sessions.is_empty() {
            drawn.push(lane(source));
        } else if is_listable(source.kind) {
            idle.push(source);
        }
    }
    if show_all {
        drawn.extend(idle.iter().map(|source| faded_lane(source, idle_window)));
    }
    Lanes {
        lanes: drawn,
        no_live: idle
            .into_iter()
            .map(|source| NoLiveRow {
                key: source.key,
                name: source.name,
            })
            .collect(),
    }
}

/// The lane of a container with listed sessions.
fn lane<R>(source: LaneSource<R>) -> Lane<R> {
    let live = source
        .sessions
        .iter()
        .filter(|session| is_live(session.kind))
        .count();
    let total = source.sessions.len();
    let (rows, bars): (Vec<R>, Vec<Vec<LaneBar>>) = source
        .sessions
        .into_iter()
        .map(|session| (session.row, session.bars))
        .unzip();
    let bars: Vec<LaneBar> = bars.into_iter().flatten().collect();
    let tracks: Vec<&Track> = bars.iter().filter_map(|bar| bar.track.as_ref()).collect();
    let segments: Vec<&ActivitySegment> = tracks
        .iter()
        .flat_map(|track| track.record.iter())
        .collect();
    let caption = tracks
        .first()
        .map(|track| lane_caption(&segments, track.window));
    Lane {
        key: source.key,
        name: source.name,
        swatch: source.swatch,
        live,
        total,
        faded: false,
        bars,
        caption,
        plan: source.plan,
        rows,
    }
}

/// The faded lane `Show all lanes` adds for a container with no listed
/// session: its swatch, an empty chart and the idle caption.
fn faded_lane<R>(source: &LaneSource<R>, window: TrackWindow) -> Lane<R> {
    Lane {
        key: source.key.clone(),
        name: source.name.clone(),
        swatch: source.swatch,
        live: 0,
        total: 0,
        faded: true,
        bars: Vec::new(),
        caption: Some(lane_caption(&[], window)),
        plan: source.plan.clone(),
        rows: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone as _, Utc};
    use protocol::{SegmentActivity, SegmentKind};

    use super::*;
    use crate::activity_track::session_track;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0)
            .single()
            .unwrap_or_default()
    }

    fn window() -> TrackWindow {
        TrackWindow::new(now(), LANE_HOURS)
    }

    fn source(key: &str, sessions: &[(&'static str, GroupKind)]) -> LaneSource<&'static str> {
        LaneSource {
            key: key.to_owned(),
            name: format!("{key} name"),
            kind: ContainerKind::Repo,
            swatch: (!sessions.is_empty()).then_some(0x00ab_cdef),
            plan: None,
            sessions: sessions
                .iter()
                .map(|&(row, kind)| LaneSession {
                    row,
                    kind,
                    bars: Vec::new(),
                })
                .collect(),
        }
    }

    fn keys<R>(lanes: &Lanes<R>) -> Vec<(&str, bool)> {
        lanes
            .lanes
            .iter()
            .map(|lane| (lane.key.as_str(), lane.faded))
            .collect()
    }

    #[test]
    fn a_container_with_a_listed_session_gets_a_lane() {
        let drawn = lanes(
            vec![source("repo:r1", &[("s1", GroupKind::Working)])],
            false,
            window(),
        );
        assert_eq!(keys(&drawn), [("repo:r1", false)]);
        assert_eq!(drawn.lanes[0].rows, ["s1"]);
        assert_eq!(drawn.lanes[0].name, "repo:r1 name");
        assert_eq!(drawn.lanes[0].swatch, Some(0x00ab_cdef));
        assert_eq!(drawn.no_live, Vec::<NoLiveRow>::new());
    }

    #[test]
    fn a_container_without_one_lands_in_the_no_live_agent_table() {
        let drawn = lanes(
            vec![
                source("repo:r1", &[("s1", GroupKind::Idle)]),
                source("repo:r2", &[]),
            ],
            false,
            window(),
        );
        assert_eq!(keys(&drawn), [("repo:r1", false)], "no lane for r2");
        assert_eq!(
            drawn.no_live,
            [NoLiveRow {
                key: "repo:r2".to_owned(),
                name: "repo:r2 name".to_owned(),
            }]
        );
    }

    #[test]
    fn show_all_lanes_adds_the_idle_container_faded() {
        let sources = || {
            vec![
                source("repo:r0", &[]),
                source("repo:r1", &[("s1", GroupKind::Working)]),
                source("repo:r2", &[]),
            ]
        };
        let drawn = lanes(sources(), true, window());
        assert_eq!(
            keys(&drawn),
            [("repo:r1", false), ("repo:r0", true), ("repo:r2", true)],
            "faded lanes follow the live ones, in sidebar order"
        );
        let faded = &drawn.lanes[1];
        assert!(faded.rows.is_empty() && faded.bars.is_empty());
        assert_eq!(faded.caption.as_deref(), Some("idle for 2h"));
        assert_eq!(faded.counts(), "0 live · 0 sessions");
        assert_eq!(drawn.no_live.len(), 2, "the table still lists them");
        assert_eq!(drawn.live_lanes(), 1, "a faded lane is not live");
    }

    #[test]
    fn a_plain_shell_container_stays_out_of_no_live_agent() {
        let of_kind =
            |key: &str, kind: ContainerKind, sessions: &[(&'static str, GroupKind)]| LaneSource {
                kind,
                ..source(key, sessions)
            };
        let drawn = lanes(
            vec![
                of_kind("standalone:sh1", ContainerKind::Shell, &[]),
                of_kind("cwd:D:/tmp", ContainerKind::Dir, &[]),
                of_kind("detached", ContainerKind::Detached, &[]),
                of_kind(
                    "standalone:sh2",
                    ContainerKind::Shell,
                    &[("s1", GroupKind::Working)],
                ),
                of_kind("ws:deck", ContainerKind::Workspace, &[]),
            ],
            true,
            window(),
        );
        assert_eq!(
            keys(&drawn),
            [("standalone:sh2", false), ("ws:deck", true)],
            "a shell with a listed session keeps its lane; only the workspace fades in"
        );
        let table: Vec<&str> = drawn.no_live.iter().map(|row| row.key.as_str()).collect();
        assert_eq!(table, ["ws:deck"]);
    }

    fn segment(
        kind: SegmentKind,
        activity: Option<SegmentActivity>,
        from: DateTime<Utc>,
        to: Option<DateTime<Utc>>,
    ) -> ActivitySegment {
        ActivitySegment {
            repo: "r1".to_owned(),
            key: "session-s1".to_owned(),
            kind,
            label: "s1".to_owned(),
            activity,
            from,
            to,
        }
    }

    /// `repo:r1` with session `s1` whose one bar holds `track`.
    fn with_track(track: Option<Track>) -> LaneSource<&'static str> {
        let mut r1 = source("repo:r1", &[("s1", GroupKind::Working)]);
        r1.sessions[0].bars = vec![LaneBar {
            key: "session-s1".to_owned(),
            label: "s1".to_owned(),
            dispatch: false,
            track,
        }];
        r1
    }

    #[test]
    fn a_lane_caption_uses_its_hosts_window() {
        let now = now();
        let host_now = now + chrono::Duration::minutes(10);
        let segments = [
            segment(
                SegmentKind::Session,
                Some(SegmentActivity::Idle),
                now - chrono::Duration::minutes(30),
                None,
            ),
            segment(
                SegmentKind::Hold,
                None,
                now + chrono::Duration::minutes(5),
                None,
            ),
        ];
        let track = session_track(
            &segments,
            "session-s1",
            TrackWindow::new(host_now, LANE_HOURS),
            false,
        );
        let drawn = lanes(vec![with_track(track)], false, window());
        assert_eq!(
            drawn.lanes[0].caption.as_deref(),
            Some("gate held now"),
            "the hold opened after the render's clock, inside the host's window"
        );
    }

    #[test]
    fn a_lane_without_tracks_draws_no_caption() {
        let drawn = lanes(vec![with_track(None)], false, window());
        assert_eq!(drawn.lanes[0].caption, None, "no record, no caption");

        let now = now();
        let idle = [segment(
            SegmentKind::Session,
            Some(SegmentActivity::Idle),
            now - chrono::Duration::minutes(130),
            None,
        )];
        let track = session_track(&idle, "session-s1", window(), false);
        let drawn = lanes(vec![with_track(track)], false, window());
        assert_eq!(
            drawn.lanes[0].caption.as_deref(),
            Some("idle for 2h"),
            "a record with no busy stretch"
        );
    }

    #[test]
    fn a_faded_lane_keeps_its_containers_accent() {
        let r2 = LaneSource {
            swatch: Some(0x0012_3456),
            ..source("repo:r2", &[])
        };
        let drawn = lanes(vec![r2], true, window());
        assert_eq!(keys(&drawn), [("repo:r2", true)]);
        assert_eq!(drawn.lanes[0].swatch, Some(0x0012_3456));
    }

    #[test]
    fn lanes_follow_sidebar_order() {
        let drawn = lanes(
            vec![
                source("ws:deck", &[("s3", GroupKind::NeedsYou)]),
                source("repo:r2", &[]),
                source(
                    "repo:r1",
                    &[("s1", GroupKind::Idle), ("s2", GroupKind::Working)],
                ),
            ],
            false,
            window(),
        );
        assert_eq!(keys(&drawn), [("ws:deck", false), ("repo:r1", false)]);
        assert_eq!(
            drawn.lanes[1].rows,
            ["s1", "s2"],
            "rows keep the sidebar's order"
        );
    }

    #[test]
    fn live_and_total_counts() {
        let drawn = lanes(
            vec![
                source(
                    "repo:r1",
                    &[
                        ("s1", GroupKind::Working),
                        ("s2", GroupKind::NeedsYou),
                        ("s3", GroupKind::Idle),
                        ("s4", GroupKind::Done),
                    ],
                ),
                source("repo:r2", &[("s5", GroupKind::Done)]),
                source("repo:r3", &[("s6", GroupKind::Idle)]),
            ],
            false,
            window(),
        );
        let counts: Vec<String> = drawn.lanes.iter().map(Lane::counts).collect();
        assert_eq!(
            counts,
            [
                "3 live · 4 sessions",
                "0 live · 1 session",
                "1 live · 1 session"
            ]
        );
        assert_eq!(drawn.heading(), "Lanes · 2 with a live agent");
    }

    /// A store whose board, with `fields` over it, holds `todo` To do issues
    /// of `r1`'s team and lists `r2` with no team.
    fn store(todo: usize, fields: &serde_json::Value) -> PlanStore {
        let issues: Vec<serde_json::Value> = (1..=todo)
            .map(|n| {
                serde_json::json!({
                    "identifier": format!("RT-{n}"), "title": format!("title {n}"), "url": "",
                    "team_key": "RT", "column": "todo", "priority": n % 5,
                })
            })
            .collect();
        let mut board = serde_json::json!({
            "fetched_at": now(),
            "repos": [
                { "repo_id": "r1", "team_key": "RT", "source": "saved" },
                { "repo_id": "r2", "source": "none" },
            ],
            "issues": issues,
        });
        if let (Some(board), Some(fields)) = (board.as_object_mut(), fields.as_object()) {
            board.extend(fields.clone());
        }
        let mut store = PlanStore::default();
        store.set_board(serde_json::from_value(board).unwrap_or_default());
        store
    }

    fn plan_of(todo: usize) -> Option<LanePlan> {
        LanePlan::of(&store(todo, &serde_json::json!({})), "r1")
    }

    #[test]
    fn a_lane_plan_names_three_issues_and_counts_the_rest() {
        let named = |n: u8| NextIssue {
            identifier: format!("RT-{n}"),
            title: format!("title {n}"),
            priority: n,
        };
        let plan = plan_of(5);
        assert_eq!(
            plan,
            Some(LanePlan {
                repo_id: "r1".to_owned(),
                todo: 5,
                next_up: vec![named(1), named(2), named(3)],
                more: 2,
            })
        );
        assert_eq!(
            plan.map(|plan| plan.todo_text()),
            Some("To do 5".to_owned())
        );
    }

    #[test]
    fn a_repo_with_nothing_to_do_still_has_a_plan() {
        let plan = plan_of(0);
        assert_eq!(
            plan,
            Some(LanePlan {
                repo_id: "r1".to_owned(),
                todo: 0,
                next_up: Vec::new(),
                more: 0,
            })
        );
        assert_eq!(plan.and_then(|plan| plan.more_text(0)), None);
    }

    #[test]
    fn no_plan_without_a_team_or_a_good_board() {
        let good = store(2, &serde_json::json!({}));
        assert_eq!(LanePlan::of(&good, "r2"), None, "no team");
        assert_eq!(LanePlan::of(&good, "r3"), None, "not on the board");
        assert_eq!(LanePlan::of(&PlanStore::default(), "r1"), None, "no board");
        let problem = store(2, &serde_json::json!({ "problem": "no_key" }));
        assert_eq!(LanePlan::of(&problem, "r1"), None, "a problem");
        let failed = serde_json::json!({ "fetched_at": null, "stale": true });
        assert_eq!(LanePlan::of(&store(2, &failed), "r1"), None, "never read");
        let stale = store(2, &serde_json::json!({ "stale": true }));
        assert!(LanePlan::of(&stale, "r1").is_some(), "a kept copy shows");
    }

    #[test]
    fn a_narrow_view_names_fewer_issues_and_counts_them_as_more() {
        let at = |todo: usize, width: f32| {
            plan_of(todo).map(|plan| {
                let shown = plan.shown(width).len();
                (shown, plan.more_text(shown))
            })
        };
        let more = |words: &str| Some(words.to_owned());
        assert_eq!(at(5, 850.0), Some((3, more("+2 more"))));
        assert_eq!(at(5, 849.0), Some((1, more("+4 more"))));
        assert_eq!(at(5, 760.0), Some((1, more("+4 more"))));
        assert_eq!(at(5, 759.0), Some((0, None)));
        assert_eq!(at(3, 850.0), Some((3, None)));
        assert_eq!(at(1, 800.0), Some((1, None)));
        assert_eq!(at(0, 800.0), Some((0, None)));
    }

    #[test]
    fn a_live_and_a_faded_lane_keep_their_containers_plan() {
        let planned = |key: &str, sessions: &[(&'static str, GroupKind)]| LaneSource {
            plan: plan_of(1),
            ..source(key, sessions)
        };
        let drawn = lanes(
            vec![
                planned("repo:r1", &[("s1", GroupKind::Working)]),
                planned("repo:r2", &[]),
            ],
            true,
            window(),
        );
        let plans: Vec<(bool, usize)> = drawn
            .lanes
            .iter()
            .filter_map(|lane| Some((lane.faded, lane.plan.as_ref()?.todo)))
            .collect();
        assert_eq!(plans, [(false, 1), (true, 1)]);
    }
}
