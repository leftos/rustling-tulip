//! The costs report a client asks for with `GetCosts`. It is read-only, so a
//! tailnet or SSH client may ask too: the All hosts view sums every host's
//! report.

use std::collections::BTreeMap;

use protocol::{
    ClientMessage, CostsAccount, CostsBar, CostsCounted, CostsDayRow, CostsFigures, CostsHourSpan,
    CostsRepoRow, CostsReport, CostsSessionLists, CostsSessionRow, CostsTile, CostsTiles,
    DaemonMessage,
};
use tracing::warn;

use super::Hub;
use super::connection::ConnCtx;
use crate::costs::report::{
    self, Bar, DayRow, Figures, RepoName, RepoRow, SessionLists, SessionRow, Skip, Tile, Tiles,
};

/// Handle the costs messages `dispatch` routes here.
pub(super) fn handle(hub: &Hub, msg: ClientMessage, ctx: &ConnCtx<'_>) {
    match msg {
        ClientMessage::GetCosts { request_id, skip } => {
            answer(hub, request_id, skip_map(skip), ctx);
        }
        other => warn!(?other, "costs::handle: routed a message it does not own"),
    }
}

/// What a `GetCosts` asks to leave out, each identity once: its
/// subscription flags combined with a logical or and its spans joined in order; an entry with an
/// empty identity is dropped.
fn skip_map(skip: Vec<CostsCounted>) -> BTreeMap<String, Skip> {
    let mut map: BTreeMap<String, Skip> = BTreeMap::new();
    for entry in skip.into_iter().filter(|entry| !entry.identity.is_empty()) {
        let kept = map.entry(entry.identity).or_default();
        kept.subscription |= entry.subscription;
        kept.spans
            .extend(entry.spans.into_iter().map(|span| (span.first, span.last)));
    }
    map
}

/// Build the costs report, leaving out what `skip` lists, and answer it from
/// a task of its own, echoing `request_id`. A report that cannot be built is
/// answered `None`, as a daemon without an accounts service is.
fn answer(hub: &Hub, request_id: Option<String>, skip: BTreeMap<String, Skip>, ctx: &ConnCtx<'_>) {
    let hub = hub.clone();
    let out_tx = ctx.out_tx.clone();
    tokio::spawn(async move {
        let report = match crate::costs::report(&hub, skip).await {
            Ok(report) => report.map(wire_report),
            Err(failure) => {
                warn!(error = %format!("{failure:#}"), "costs: the report could not be built; none sent");
                None
            }
        };
        let _ = out_tx.send(DaemonMessage::Costs { request_id, report });
    });
}

/// The wire form of `report`.
fn wire_report(report: report::CostsReport) -> CostsReport {
    CostsReport {
        tiles: wire_tiles(report.tiles),
        subscriptions_per_day_usd: report.subscriptions_per_day_usd,
        bars: report.bars.into_iter().map(wire_bar).collect(),
        by_repository: report
            .by_repository
            .into_iter()
            .map(wire_repo_row)
            .collect(),
        by_day: report.by_day.into_iter().map(wire_day_row).collect(),
        by_session: wire_session_lists(report.by_session),
        accounts: report
            .accounts
            .into_iter()
            .map(|account| CostsAccount {
                key: account.key,
                price_usd: account.price_usd,
                identity: account.identity,
            })
            .collect(),
        counted: report
            .counted
            .into_iter()
            .map(|(identity, counted)| CostsCounted {
                identity,
                subscription: counted.subscription,
                spans: counted
                    .spans
                    .into_iter()
                    .map(|(first, last)| CostsHourSpan { first, last })
                    .collect(),
            })
            .collect(),
        since: report.since,
        dispatch_label: report.dispatch_label,
    }
}

fn wire_tiles(tiles: Tiles) -> CostsTiles {
    CostsTiles {
        today: wire_tile(tiles.today),
        week: wire_tile(tiles.week),
        month: wire_tile(tiles.month),
        all: wire_tile(tiles.all),
    }
}

fn wire_tile(tile: Tile) -> CostsTile {
    CostsTile {
        share_usd: tile.share_usd,
        api_usd: tile.api_usd,
        dispatch_usd: tile.dispatch_usd,
        subscriptions_usd: tile.subscriptions_usd,
        partly_counted: tile.partly_counted,
    }
}

fn wire_figures(figures: Figures) -> CostsFigures {
    CostsFigures {
        share_usd: figures.share_usd,
        api_usd: figures.api_usd,
        dispatch_usd: figures.dispatch_usd,
    }
}

fn wire_bar(bar: Bar) -> CostsBar {
    CostsBar {
        day: bar.day,
        share_usd: bar.share_usd,
        api_usd: bar.api_usd,
        dispatch_usd: bar.dispatch_usd,
    }
}

fn wire_repo_row(row: RepoRow) -> CostsRepoRow {
    CostsRepoRow {
        label: row.label,
        matched: matches!(row.repo, RepoName::Matched(_)),
        today: wire_figures(row.today),
        week: wire_figures(row.week),
        month: wire_figures(row.month),
    }
}

/// The wire form of `row`; a count past `u32::MAX` is sent as `u32::MAX`.
fn wire_day_row(row: DayRow) -> CostsDayRow {
    CostsDayRow {
        day: row.day,
        share_usd: row.share_usd,
        api_usd: row.api_usd,
        dispatch_usd: row.dispatch_usd,
        sessions: u32::try_from(row.sessions).unwrap_or(u32::MAX),
    }
}

fn wire_session_lists(lists: SessionLists) -> CostsSessionLists {
    let wire = |rows: Vec<SessionRow>| rows.into_iter().map(wire_session_row).collect();
    CostsSessionLists {
        today: wire(lists.today),
        week: wire(lists.week),
        month: wire(lists.month),
    }
}

fn wire_session_row(row: SessionRow) -> CostsSessionRow {
    CostsSessionRow {
        label: row.label,
        repo: row.repo,
        share_usd: row.share_usd,
        api_usd: row.api_usd,
    }
}

#[cfg(test)]
#[expect(
    clippy::panic,
    clippy::expect_used,
    reason = "a test asserts its preconditions and a wrong reply fails it loudly"
)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use agent_api::accounts::{AccountPrice, ShareLedger, UsageWeight, UsageWeights};
    use agent_api::{AccountsError, AccountsService, AccountsSnapshot, PollReport, PollScope};
    use chrono::Utc;
    use protocol::{ClientMessage, CostsCounted, CostsHourSpan, CostsReport, DaemonMessage};

    use crate::accounts::{Accounts, SharedAccounts};
    use crate::server::accounts::fake::ask_as;
    use crate::server::connection::AuthKind;
    use crate::server::test_support::test_hub;

    /// An account service whose ledger and weights are fixed.
    struct Fixed {
        ledger: ShareLedger,
        weights: UsageWeights,
    }

    impl AccountsService for Fixed {
        fn snapshot(&self) -> Result<AccountsSnapshot, AccountsError> {
            Ok(AccountsSnapshot::default())
        }

        fn poll(&self, _scope: PollScope) -> Result<PollReport, AccountsError> {
            Ok(PollReport::default())
        }

        fn begin_shutdown(&self, _bound: Duration) -> bool {
            true
        }

        fn usage_weights(&self) -> Result<UsageWeights, AccountsError> {
            Ok(self.weights.clone())
        }

        fn share_ledger(&self) -> Result<ShareLedger, AccountsError> {
            Ok(self.ledger.clone())
        }
    }

    /// A `GetCosts` request carrying `request_id` `id`.
    fn ask_costs(id: &str) -> ClientMessage {
        ClientMessage::GetCosts {
            request_id: Some(id.to_owned()),
            skip: Vec::new(),
        }
    }

    /// The request id and report of a `Costs` reply.
    fn costs_of(reply: DaemonMessage) -> (Option<String>, Option<CostsReport>) {
        let DaemonMessage::Costs { request_id, report } = reply else {
            panic!("not a costs reply: {reply:?}");
        };
        (request_id, report)
    }

    #[tokio::test]
    async fn get_costs_answers_with_the_report_and_echoes_the_request_id() {
        let (mut hub, _scratch) = test_hub("costs-reply");
        let hour = Utc::now().format("%Y-%m-%dT%H:00:00Z").to_string();
        let fixed = Fixed {
            ledger: ShareLedger {
                hours: [(hour.clone(), 6.0)].into_iter().collect(),
                accounts: vec![AccountPrice {
                    key: "account-1".to_owned(),
                    price_usd: 180.0,
                    identity: String::new(),
                }],
                ..ShareLedger::default()
            },
            weights: UsageWeights {
                hours: [(
                    hour,
                    vec![UsageWeight {
                        cwd: String::new(),
                        conversation: "c-unknown".to_owned(),
                        usd: 4.0,
                    }],
                )]
                .into_iter()
                .collect(),
            },
        };
        hub.accounts = Some(Accounts::new(Arc::new(fixed) as SharedAccounts));

        let reply = ask_as(&hub, ask_costs("c1"), &AuthKind::Local).await;

        let (request_id, report) = costs_of(reply);
        assert_eq!(request_id.as_deref(), Some("c1"));
        let report = report.expect("a daemon with an accounts service sends a report");
        // The week, not today: the current UTC hour can start on yesterday's
        // local day just after local midnight.
        assert_eq!(report.tiles.week.share_usd, 6.0);
        assert_eq!(report.tiles.week.api_usd, 4.0);
        let accounts: Vec<(&str, f64)> = report
            .accounts
            .iter()
            .map(|account| (account.key.as_str(), account.price_usd))
            .collect();
        assert_eq!(accounts, [("account-1", 180.0)]);
        let sessions: Vec<(&str, f64)> = report
            .by_session
            .week
            .iter()
            .map(|row| (row.label.as_str(), row.share_usd))
            .collect();
        assert_eq!(sessions, [(crate::costs::report::OTHER_SESSIONS, 6.0)]);
        assert_eq!(report.bars.len(), 30, "{:?}", report.bars);
        assert!(
            report.by_repository.iter().all(|row| !row.matched),
            "{:?}",
            report.by_repository
        );
    }

    #[tokio::test]
    async fn a_get_costs_with_a_skip_answers_without_the_skipped_share() {
        let (mut hub, _scratch) = test_hub("costs-skip");
        let hour = Utc::now().format("%Y-%m-%dT%H:00:00Z").to_string();
        let fixed = Fixed {
            ledger: ShareLedger {
                hours: [(hour.clone(), 3.0)].into_iter().collect(),
                identity_hours: [(hour.clone(), [("a".to_owned(), 2.0)].into_iter().collect())]
                    .into_iter()
                    .collect(),
                accounts: vec![AccountPrice {
                    key: "account-1".to_owned(),
                    price_usd: 180.0,
                    identity: "a".to_owned(),
                }],
            },
            weights: UsageWeights::default(),
        };
        hub.accounts = Some(Accounts::new(Arc::new(fixed) as SharedAccounts));
        let entry = |identity: &str, subscription: bool, spans: &[&String]| CostsCounted {
            identity: identity.to_owned(),
            subscription,
            spans: spans
                .iter()
                .map(|hour| CostsHourSpan {
                    first: (*hour).clone(),
                    last: (*hour).clone(),
                })
                .collect(),
        };
        // A repeated identity ORs its flags and joins its spans; an empty
        // identity is dropped.
        let ask = ClientMessage::GetCosts {
            request_id: Some("c3".to_owned()),
            skip: vec![
                entry("a", false, &[&hour]),
                entry("", true, &[&hour]),
                entry("a", true, &[]),
            ],
        };

        let reply = ask_as(&hub, ask, &AuthKind::Local).await;

        let (_, report) = costs_of(reply);
        let report = report.expect("a daemon with an accounts service sends a report");
        // The week, not today: the current UTC hour can start on yesterday's
        // local day just after local midnight.
        assert_eq!(report.tiles.week.share_usd, 1.0);
        assert!(
            !report
                .counted
                .iter()
                .filter(|counted| counted.identity == "a")
                .flat_map(|counted| &counted.spans)
                .any(|span| span.first <= hour && hour <= span.last),
            "{:?}",
            report.counted
        );
        assert!(report.accounts.is_empty(), "{:?}", report.accounts);
    }

    #[tokio::test]
    async fn get_costs_without_an_accounts_service_answers_none() {
        let (hub, _scratch) = test_hub("costs-none-reply");

        let reply = ask_as(&hub, ask_costs("c2"), &AuthKind::Local).await;

        assert_eq!(costs_of(reply), (Some("c2".to_owned()), None));
    }
}
