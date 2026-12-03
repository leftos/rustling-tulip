//! The Costs tab's model: every text, figure and row the tab draws, built
//! from a [`CostsReport`] and the local day. Plain Rust with unit tests;
//! [`crate::costs_view`] only renders what this returns.

use chrono::{NaiveDate, NaiveDateTime};
use protocol::{CostsReport, CostsSessionRow, CostsTile};

use crate::dashboard_rows::format_cost;

/// The tab body when This PC's daemon does not list `costs`.
pub(crate) const NO_FEATURE_TEXT: &str = "This host's daemon does not report costs.";
/// The tab body before the first reply.
pub(crate) const LOADING_TEXT: &str = "Loading costs…";
/// The tab body when the daemon answered with no report.
pub(crate) const NOT_KEPT_TEXT: &str = "This host keeps no costs.";
/// The chart's text when every bar is zero.
pub(crate) const NO_SPEND_TEXT: &str = "No spend recorded yet.";
/// The By repository box's text with no rows.
pub(crate) const NO_REPOS_TEXT: &str = "Nothing recorded yet.";
/// The By day box's text with no rows.
pub(crate) const NO_DAYS_TEXT: &str = "Days appear here as they are recorded.";
/// The By session box's text with no rows.
pub(crate) const NO_SESSIONS_TEXT: &str = "No sessions have cost anything yet.";
/// The banner's lead, before its sentence.
pub(crate) const PARTLY_LABEL: &str = "◆ Partly counted";
/// The chart box's heading.
pub(crate) const CHART_TITLE: &str = "Daily spend · last 30 days";
/// The By session row the daemon names for conversations no session names.
const OTHER_SESSIONS: &str = "Other sessions";
/// A zero share's cell.
pub(crate) const DASH: &str = "—";
/// The By day rows shown while folded.
const FOLDED_DAYS: usize = 7;
/// The bar indexes with a day label under them; the last bar reads "Today".
const LABELLED_BARS: [usize; 4] = [0, 7, 14, 21];
/// The chart's headroom over its tallest figure.
const HEADROOM: f64 = 1.1;

/// The local times the tab's texts are relative to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Days {
    /// The local day today.
    pub today: NaiveDate,
    /// When counting began, in local time.
    pub since: Option<NaiveDateTime>,
}

/// What the tab body shows.
#[derive(Debug, PartialEq)]
pub(crate) enum Body<'a> {
    NoFeature,
    Loading,
    NotKept,
    Report(&'a CostsReport),
}

impl Body<'_> {
    /// The body's one line of text, for every state but a report.
    pub(crate) fn text(&self) -> Option<&'static str> {
        match self {
            Body::NoFeature => Some(NO_FEATURE_TEXT),
            Body::Loading => Some(LOADING_TEXT),
            Body::NotKept => Some(NOT_KEPT_TEXT),
            Body::Report(_) => None,
        }
    }
}

/// The body for a host that does (`supported`) or does not list `costs`,
/// given whether it has `answered` and the report its answer carried.
pub(crate) fn body(supported: bool, answered: bool, report: Option<&CostsReport>) -> Body<'_> {
    match (supported, answered, report) {
        (false, _, _) => Body::NoFeature,
        (true, false, _) => Body::Loading,
        (true, true, None) => Body::NotKept,
        (true, true, Some(report)) => Body::Report(report),
    }
}

/// A figure in dollars and cents, as the Dashboard header writes one.
pub(crate) fn money(usd: f64) -> String {
    format_cost(Some(usd))
}

/// A figure in whole dollars.
fn whole(usd: f64) -> String {
    format!("${usd:.0}")
}

/// `3 Dec`.
fn short_day(day: NaiveDate) -> String {
    day.format("%-d %b").to_string()
}

/// The Dashboard header's Today figure: the share and the API figure.
pub(crate) fn header_today(report: &CostsReport) -> (String, String) {
    let today = &report.tiles.today;
    (money(today.share_usd), money(today.api_usd))
}

/// The header's meta line: the accounts, their monthly prices and, once
/// known, when counting began.
pub(crate) fn meta(report: &CostsReport, days: &Days) -> String {
    let count = report.accounts.len();
    let noun = if count == 1 { "account" } else { "accounts" };
    let monthly: f64 = report
        .accounts
        .iter()
        .map(|account| account.price_usd)
        .sum();
    let since = days
        .since
        .map(|since| format!(" · since {}", short_day(since.date())))
        .unwrap_or_default();
    format!(
        "Subscription share of {count} {noun} · {}/mo{since}",
        whole(monthly)
    )
}

/// The header's right-hand text: when the report arrived.
pub(crate) fn updated(at: NaiveDateTime) -> String {
    format!("Updated {}", at.format("%H:%M"))
}

/// The Partly counted banner's sentence, when a tile is partly counted and
/// counting has a start.
pub(crate) fn banner(report: &CostsReport, days: &Days) -> Option<String> {
    let tiles = &report.tiles;
    let partly = [&tiles.today, &tiles.week, &tiles.month, &tiles.all]
        .iter()
        .any(|tile| tile.partly_counted);
    let since = days.since.filter(|_| partly)?;
    Some(format!(
        "Counting began {}; spend before then is missing.",
        since.format("%-d %b %H:%M")
    ))
}

/// Which of the four tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TileKind {
    Today,
    Week,
    Month,
    All,
}

impl TileKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            TileKind::Today => "Today",
            TileKind::Week => "7 days",
            TileKind::Month => "30 days",
            TileKind::All => "All",
        }
    }

    pub(crate) fn selector(self) -> &'static str {
        match self {
            TileKind::Today => "costs-tile-today",
            TileKind::Week => "costs-tile-week",
            TileKind::Month => "costs-tile-month",
            TileKind::All => "costs-tile-all",
        }
    }

    /// The span the subscriptions' cost covers, in the foot's words.
    fn span(self) -> &'static str {
        match self {
            TileKind::Today => "day",
            TileKind::Week => "week",
            TileKind::Month | TileKind::All => "30 days",
        }
    }
}

/// One tile's texts.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Tile {
    pub kind: TileKind,
    /// The big figure: the share.
    pub value: String,
    /// `share $x.xx`.
    pub share: String,
    /// `API $y.yy`, muted.
    pub api: String,
    pub foot: Option<Foot>,
}

/// A tile's foot line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Foot {
    pub text: String,
    /// Drawn in the asking colour: the range is partly counted.
    pub asking: bool,
}

/// The four tiles, Today first.
pub(crate) fn tiles(report: &CostsReport, days: &Days) -> Vec<Tile> {
    let tiles = &report.tiles;
    [
        (TileKind::Today, &tiles.today),
        (TileKind::Week, &tiles.week),
        (TileKind::Month, &tiles.month),
        (TileKind::All, &tiles.all),
    ]
    .into_iter()
    .map(|(kind, tile)| Tile {
        kind,
        value: money(tile.share_usd),
        share: format!("share {}", money(tile.share_usd)),
        api: format!("API {}", money(tile.api_usd)),
        foot: tile_foot(kind, tile, days),
    })
    .collect()
}

/// A tile's foot: when counting began for a partly counted range, else the
/// share's part of the subscriptions (or, on All, the daily average).
fn tile_foot(kind: TileKind, tile: &CostsTile, days: &Days) -> Option<Foot> {
    if tile.partly_counted
        && let Some(since) = days.since
    {
        let at = if kind == TileKind::Today {
            since.format("%H:%M").to_string()
        } else {
            short_day(since.date())
        };
        return Some(Foot {
            text: format!("counted since {at}"),
            asking: true,
        });
    }
    let text = if kind == TileKind::All {
        average_foot(tile, days)?
    } else {
        subscriptions_foot(kind, tile)?
    };
    Some(Foot {
        text,
        asking: false,
    })
}

/// `50% of the subscriptions' day ($19)`, when the range has a
/// subscriptions cost above zero.
fn subscriptions_foot(kind: TileKind, tile: &CostsTile) -> Option<String> {
    let subscriptions = tile.subscriptions_usd.filter(|usd| *usd > 0.0)?;
    let percent = (tile.share_usd / subscriptions * 100.0).round();
    Some(format!(
        "{percent:.0}% of the subscriptions' {} ({})",
        kind.span(),
        whole(subscriptions)
    ))
}

/// `since 12 Sep · $4.10 a day on average`: the share over the whole local
/// days from counting's start to today, at least one.
fn average_foot(tile: &CostsTile, days: &Days) -> Option<String> {
    let since = days.since?;
    let count = (days.today - since.date()).num_days().max(1);
    let count = f64::from(u32::try_from(count).unwrap_or(u32::MAX));
    Some(format!(
        "since {} · ${:.2} a day on average",
        short_day(since.date()),
        tile.share_usd / count
    ))
}

/// The 30-day chart: each bar's height as a part of the scale, the dashed
/// subscriptions line's, and the labels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chart {
    /// Each bar's height over the scale, oldest first; the last is today.
    pub bars: Vec<f64>,
    /// The subscriptions line's height over the scale, when it is above zero.
    pub line: Option<f64>,
    /// The y label at the scale's top, in whole dollars.
    pub top: String,
    /// `subscriptions, $19.35 a day`, with the line.
    pub legend: Option<String>,
    /// The x labels: a bar index and its text.
    pub labels: Vec<(usize, String)>,
}

/// The chart, scaled to the larger of the tallest bar and the subscriptions
/// per day, with headroom; `None` while every bar is zero.
pub(crate) fn chart(report: &CostsReport) -> Option<Chart> {
    let tallest = report
        .bars
        .iter()
        .map(|bar| bar.share_usd)
        .fold(0.0_f64, f64::max);
    if tallest <= 0.0 {
        return None;
    }
    let per_day = report.subscriptions_per_day_usd;
    let scale = tallest.max(per_day) * HEADROOM;
    let last = report.bars.len() - 1;
    let mut labels: Vec<(usize, String)> = LABELLED_BARS
        .iter()
        .filter(|&&index| index < last)
        .map(|&index| (index, short_day(report.bars[index].day)))
        .collect();
    labels.push((last, "Today".to_owned()));
    let line = (per_day > 0.0).then_some(per_day / scale);
    Some(Chart {
        bars: report
            .bars
            .iter()
            .map(|bar| bar.share_usd / scale)
            .collect(),
        line,
        top: whole(scale),
        legend: line.map(|_| format!("subscriptions, ${per_day:.2} a day")),
        labels,
    })
}

/// A share cell: the figure, or a dash for zero.
fn share_cell(usd: f64) -> String {
    if usd > 0.0 {
        money(usd)
    } else {
        DASH.to_owned()
    }
}

/// One By repository row: its name and its Today, 7 d and 30 d shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepoRow {
    pub label: String,
    /// `false` for the row no repository matched, drawn muted.
    pub matched: bool,
    pub cells: [String; 3],
}

/// The By repository rows, in the report's order.
pub(crate) fn repo_rows(report: &CostsReport) -> Vec<RepoRow> {
    report
        .by_repository
        .iter()
        .map(|row| RepoRow {
            label: row.label.clone(),
            matched: row.matched,
            cells: [
                share_cell(row.today.share_usd),
                share_cell(row.week.share_usd),
                share_cell(row.month.share_usd),
            ],
        })
        .collect()
}

/// The By repository footer row: the tiles' shares.
pub(crate) fn repo_total(report: &CostsReport) -> RepoRow {
    let tiles = &report.tiles;
    RepoRow {
        label: "All".to_owned(),
        matched: true,
        cells: [
            share_cell(tiles.today.share_usd),
            share_cell(tiles.week.share_usd),
            share_cell(tiles.month.share_usd),
        ],
    }
}

/// One By day row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DayRow {
    pub label: String,
    /// Today's row, labelled `Today` in bold.
    pub today: bool,
    pub share: String,
    pub api: String,
    pub sessions: String,
}

/// The By day rows, newest first: 7, or all 30 when `all`.
pub(crate) fn day_rows(report: &CostsReport, today: NaiveDate, all: bool) -> Vec<DayRow> {
    let shown = if all { usize::MAX } else { FOLDED_DAYS };
    report
        .by_day
        .iter()
        .take(shown)
        .map(|row| {
            let is_today = row.day == today;
            DayRow {
                label: if is_today {
                    "Today".to_owned()
                } else {
                    row.day.format("%a %-d %b").to_string()
                },
                today: is_today,
                share: money(row.share_usd),
                api: money(row.api_usd),
                sessions: row.sessions.to_string(),
            }
        })
        .collect()
}

/// The By day box's link, which shows the other count of rows.
pub(crate) fn day_toggle(all: bool) -> &'static str {
    if all { "Show 7 days" } else { "Show 30 days" }
}

/// The By session switch's range.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SessionRange {
    #[default]
    Today,
    Week,
    Month,
}

/// The switch's segments: the range, its label and its selector.
pub(crate) const SESSION_RANGES: [(SessionRange, &str, &str); 3] = [
    (SessionRange::Today, "Today", "costs-session-today"),
    (SessionRange::Week, "7 d", "costs-session-week"),
    (SessionRange::Month, "30 d", "costs-session-month"),
];

/// `By session · today`.
pub(crate) fn session_title(range: SessionRange) -> String {
    let span = match range {
        SessionRange::Today => "today",
        SessionRange::Week => "7 days",
        SessionRange::Month => "30 days",
    };
    format!("By session · {span}")
}

/// One By session row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionRow {
    pub label: String,
    /// The repository's name, or empty.
    pub repo: String,
    pub share: String,
    pub api: String,
    /// The Other sessions row, drawn muted and last.
    pub other: bool,
}

/// The By session rows of `range`, with Other sessions last.
pub(crate) fn session_rows(report: &CostsReport, range: SessionRange) -> Vec<SessionRow> {
    let lists = &report.by_session;
    let list = match range {
        SessionRange::Today => &lists.today,
        SessionRange::Week => &lists.week,
        SessionRange::Month => &lists.month,
    };
    let (other, named): (Vec<&CostsSessionRow>, Vec<&CostsSessionRow>) =
        list.iter().partition(|row| row.label == OTHER_SESSIONS);
    named
        .into_iter()
        .chain(other)
        .map(|row| SessionRow {
            label: row.label.clone(),
            repo: row.repo.clone().unwrap_or_default(),
            share: money(row.share_usd),
            api: money(row.api_usd),
            other: row.label == OTHER_SESSIONS,
        })
        .collect()
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;
    use chrono::Days as ChronoDays;
    use protocol::{
        CostsAccount, CostsBar, CostsDayRow, CostsFigures, CostsRepoRow, CostsSessionLists,
        CostsTiles,
    };

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap_or_default()
    }

    fn at(day: NaiveDate, h: u32, m: u32) -> NaiveDateTime {
        day.and_hms_opt(h, m, 0).unwrap_or_default()
    }

    fn today() -> NaiveDate {
        day(2026, 11, 30)
    }

    fn days_since(since: Option<NaiveDateTime>) -> Days {
        Days {
            today: today(),
            since,
        }
    }

    fn tile(share_usd: f64, subscriptions_usd: Option<f64>) -> CostsTile {
        CostsTile {
            share_usd,
            api_usd: share_usd * 3.0,
            subscriptions_usd,
            partly_counted: false,
        }
    }

    fn figures(share_usd: f64) -> CostsFigures {
        CostsFigures {
            share_usd,
            api_usd: share_usd * 2.0,
        }
    }

    fn session(label: &str, repo: Option<&str>, share_usd: f64) -> CostsSessionRow {
        CostsSessionRow {
            label: label.to_owned(),
            repo: repo.map(str::to_owned),
            share_usd,
            api_usd: share_usd * 4.0,
        }
    }

    fn report() -> CostsReport {
        let bars = (0..30_u64)
            .map(|back| {
                let bar_day = today() - ChronoDays::new(29 - back);
                CostsBar {
                    day: bar_day,
                    share_usd: if back == 29 { 10.0 } else { 2.0 },
                    api_usd: 5.0,
                }
            })
            .collect();
        let by_day = (0..30_u64)
            .map(|back| CostsDayRow {
                day: today() - ChronoDays::new(back),
                share_usd: 1.5,
                api_usd: 6.0,
                sessions: 3,
            })
            .collect();
        CostsReport {
            tiles: CostsTiles {
                today: tile(9.5, Some(19.0)),
                week: tile(67.5, Some(135.0)),
                month: tile(290.5, Some(581.0)),
                all: tile(90.0, None),
            },
            subscriptions_per_day_usd: 20.0,
            bars,
            by_repository: vec![
                CostsRepoRow {
                    label: "tulip".to_owned(),
                    matched: true,
                    today: figures(4.0),
                    week: figures(20.0),
                    month: figures(80.0),
                },
                CostsRepoRow {
                    label: "Not matched to a repository".to_owned(),
                    matched: false,
                    today: figures(0.0),
                    week: figures(1.25),
                    month: figures(3.0),
                },
            ],
            by_day,
            by_session: CostsSessionLists {
                today: vec![
                    session(OTHER_SESSIONS, None, 0.5),
                    session("fix the tabs", Some("tulip"), 3.0),
                ],
                week: vec![session("week one", Some("tulip"), 12.0)],
                month: vec![],
            },
            accounts: vec![
                CostsAccount {
                    key: "a".to_owned(),
                    price_usd: 200.0,
                },
                CostsAccount {
                    key: "b".to_owned(),
                    price_usd: 100.0,
                },
            ],
            since: None,
        }
    }

    fn foot(text: &str, asking: bool) -> Foot {
        Foot {
            text: text.to_owned(),
            asking,
        }
    }

    #[test]
    fn each_tile_foot_reads_its_part_of_the_subscriptions() {
        let since = Some(at(day(2026, 11, 21), 8, 0));
        let feet: Vec<Option<Foot>> = tiles(&report(), &days_since(since))
            .into_iter()
            .map(|tile| tile.foot)
            .collect();
        assert_eq!(
            feet,
            [
                Some(foot("50% of the subscriptions' day ($19)", false)),
                Some(foot("50% of the subscriptions' week ($135)", false)),
                Some(foot("50% of the subscriptions' 30 days ($581)", false)),
                Some(foot("since 21 Nov · $10.00 a day on average", false)),
            ]
        );
    }

    #[test]
    fn a_tile_shows_its_share_and_api_figures() {
        let tiles = tiles(&report(), &days_since(None));
        let today = &tiles[0];
        assert_eq!(today.kind.label(), "Today");
        assert_eq!(today.value, "$9.50");
        assert_eq!(today.share, "share $9.50");
        assert_eq!(today.api, "API $28.50");
        assert_eq!(tiles[3].kind.selector(), "costs-tile-all");
    }

    #[test]
    fn a_partly_counted_tile_reads_when_counting_began() {
        let mut report = report();
        report.tiles.today.partly_counted = true;
        report.tiles.week.partly_counted = true;
        report.tiles.all.partly_counted = true;
        let since = Some(at(day(2026, 11, 28), 11, 2));
        let tiles = tiles(&report, &days_since(since));
        assert_eq!(tiles[0].foot, Some(foot("counted since 11:02", true)));
        assert_eq!(tiles[1].foot, Some(foot("counted since 28 Nov", true)));
        assert_eq!(
            tiles[2].foot,
            Some(foot("50% of the subscriptions' 30 days ($581)", false))
        );
        assert_eq!(tiles[3].foot, Some(foot("counted since 28 Nov", true)));
    }

    #[test]
    fn a_tile_without_subscriptions_or_a_start_has_no_foot() {
        let mut report = report();
        report.tiles.today.subscriptions_usd = None;
        report.tiles.week.subscriptions_usd = Some(0.0);
        let tiles = tiles(&report, &days_since(None));
        assert_eq!(tiles[0].foot, None, "no subscriptions cost");
        assert_eq!(tiles[1].foot, None, "a zero subscriptions cost");
        assert_eq!(tiles[3].foot, None, "All without a start");
    }

    #[test]
    fn the_percent_rounds_to_the_nearest_whole() {
        let mut report = report();
        report.tiles.today = tile(1.0, Some(8.0));
        report.tiles.week = tile(1.0, Some(3.0));
        let tiles = tiles(&report, &days_since(None));
        assert_eq!(
            tiles[0].foot,
            Some(foot("13% of the subscriptions' day ($8)", false))
        );
        assert_eq!(
            tiles[1].foot,
            Some(foot("33% of the subscriptions' week ($3)", false))
        );
    }

    #[test]
    fn the_all_average_divides_by_at_least_one_day() {
        let since = Some(at(today(), 6, 0));
        let tiles = tiles(&report(), &days_since(since));
        assert_eq!(
            tiles[3].foot,
            Some(foot("since 30 Nov · $90.00 a day on average", false))
        );
    }

    #[test]
    fn the_chart_scales_to_the_larger_of_the_bars_and_the_line() {
        let chart = chart(&report()).expect("a report with spend has a chart");
        assert_eq!(chart.bars.len(), 30);
        assert!(
            (chart.bars[29] - 10.0 / 22.0).abs() < 1e-9,
            "{:?}",
            chart.bars
        );
        assert!((chart.line.unwrap_or_default() - 20.0 / 22.0).abs() < 1e-9);
        assert_eq!(chart.top, "$22");
        assert_eq!(chart.legend.as_deref(), Some("subscriptions, $20.00 a day"));
        assert_eq!(
            chart.labels,
            [
                (0, "1 Nov".to_owned()),
                (7, "8 Nov".to_owned()),
                (14, "15 Nov".to_owned()),
                (21, "22 Nov".to_owned()),
                (29, "Today".to_owned()),
            ]
        );
    }

    #[test]
    fn a_bar_above_the_line_sets_the_scale() {
        let mut report = report();
        report.subscriptions_per_day_usd = 0.0;
        report.bars[3].share_usd = 50.0;
        let chart = chart(&report).expect("a report with spend has a chart");
        assert_eq!(chart.top, "$55");
        assert_eq!(chart.line, None);
        assert_eq!(chart.legend, None);
    }

    #[test]
    fn a_chart_of_zero_bars_is_none() {
        let mut report = report();
        for bar in &mut report.bars {
            bar.share_usd = 0.0;
        }
        assert_eq!(chart(&report), None);
    }

    #[test]
    fn the_by_day_rows_show_seven_or_thirty_with_today_first() {
        let report = report();
        let seven = day_rows(&report, today(), false);
        assert_eq!(seven.len(), 7);
        assert_eq!(seven[0].label, "Today");
        assert!(seven[0].today);
        assert_eq!(seven[1].label, "Sun 29 Nov");
        assert!(!seven[1].today);
        assert_eq!(seven[1].share, "$1.50");
        assert_eq!(seven[1].api, "$6.00");
        assert_eq!(seven[1].sessions, "3");
        assert_eq!(day_rows(&report, today(), true).len(), 30);
        assert_eq!(day_toggle(false), "Show 30 days");
        assert_eq!(day_toggle(true), "Show 7 days");
    }

    #[test]
    fn the_by_repo_rows_dash_a_zero_and_total_the_tiles() {
        let report = report();
        let rows = repo_rows(&report);
        assert_eq!(
            rows[0].cells,
            ["$4.00", "$20.00", "$80.00"].map(str::to_owned)
        );
        assert!(!rows[1].matched);
        assert_eq!(rows[1].cells, [DASH, "$1.25", "$3.00"].map(str::to_owned));
        let total = repo_total(&report);
        assert_eq!(total.label, "All");
        assert_eq!(
            total.cells,
            ["$9.50", "$67.50", "$290.50"].map(str::to_owned)
        );
    }

    #[test]
    fn the_session_rows_follow_the_range_with_other_sessions_last() {
        let report = report();
        let today_rows = session_rows(&report, SessionRange::Today);
        let labels: Vec<&str> = today_rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["fix the tabs", OTHER_SESSIONS]);
        assert_eq!(today_rows[0].repo, "tulip");
        assert_eq!(today_rows[0].share, "$3.00");
        assert_eq!(today_rows[0].api, "$12.00");
        assert!(today_rows[1].other);
        assert_eq!(today_rows[1].repo, "");
        let week = session_rows(&report, SessionRange::Week);
        assert_eq!(week.len(), 1);
        assert_eq!(week[0].label, "week one");
        assert_eq!(
            session_rows(&report, SessionRange::Month),
            Vec::<SessionRow>::new()
        );
        assert_eq!(session_title(SessionRange::Week), "By session · 7 days");
    }

    #[test]
    fn the_body_picks_the_empty_state() {
        let report = report();
        assert_eq!(body(false, true, Some(&report)), Body::NoFeature);
        assert_eq!(body(true, false, None), Body::Loading);
        assert_eq!(body(true, true, None), Body::NotKept);
        assert_eq!(body(true, true, Some(&report)), Body::Report(&report));
        assert_eq!(body(false, false, None).text(), Some(NO_FEATURE_TEXT));
        assert_eq!(body(true, false, None).text(), Some("Loading costs…"));
        assert_eq!(
            body(true, true, None).text(),
            Some("This host keeps no costs.")
        );
    }

    #[test]
    fn the_header_names_the_accounts_and_the_start() {
        let report = report();
        assert_eq!(
            meta(&report, &days_since(None)),
            "Subscription share of 2 accounts · $300/mo"
        );
        let since = Some(at(day(2026, 9, 12), 4, 0));
        assert_eq!(
            meta(&report, &days_since(since)),
            "Subscription share of 2 accounts · $300/mo · since 12 Sep"
        );
        assert_eq!(updated(at(today(), 14, 32)), "Updated 14:32");
        assert_eq!(
            header_today(&report),
            ("$9.50".to_owned(), "$28.50".to_owned())
        );
    }

    #[test]
    fn the_banner_shows_only_while_a_tile_is_partly_counted() {
        let mut report = report();
        let since = Some(at(day(2026, 11, 28), 11, 2));
        assert_eq!(banner(&report, &days_since(since)), None);
        report.tiles.month.partly_counted = true;
        assert_eq!(
            banner(&report, &days_since(since)).as_deref(),
            Some("Counting began 28 Nov 11:02; spend before then is missing.")
        );
    }
}
