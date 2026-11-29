//! The Dashboard's By repo lanes, as plain data: one lane per repo or
//! workspace with a listed session, in the sidebar's order, with its live and
//! total counts, the two-hour bars of its sessions and dispatch runs, and its
//! caption; then the No live agent table of the containers with none, and,
//! while `Show all lanes` is on, a faded lane for each of those too.

use protocol::ActivitySegment;

use crate::activity_track::{Track, TrackWindow, lane_caption};
use crate::dashboard::GroupKind;
use crate::dashboard_rows::RowCells;
use crate::sidebar::ContainerKind;

/// The `Show all lanes` button's label.
pub const SHOW_ALL_LANES: &str = "Show all lanes";
/// The table of containers with no listed session.
pub const NO_LIVE_HEADING: &str = "No live agent";
/// A waiting lane row's now line: the Need you column above answers it.
pub const ANSWER_IN_NEED_YOU: &str = "Answer in Need you above";
/// The hours a lane's chart covers, up to now.
pub(crate) const LANE_HOURS: u32 = 2;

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
}
