//! The costs report: the subscription share split by the usage weights into
//! repos, local days and sessions ([`report`]), assembled from the hub: the
//! account service's share ledger, weights and dispatched runs' spend, the
//! registered repos, and the live and ended sessions that name each
//! conversation.

mod repo_of;
pub(crate) mod report;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use agent_api::AccountsService;
use agent_api::accounts::DispatchSpend;
use anyhow::Context as _;
use chrono::Local;
use protocol::{HistoryEntry, SessionSnapshot};

use self::repo_of::RegisteredRepos;
use self::report::{CostsReport, RepoName, ReportInput, SessionLabel, Skip};
use crate::paths::Dirs;
use crate::server::Hub;

/// The costs report for today on this host, leaving out what `skip` lists
/// for each identity ([`ReportInput::skip`]); `None` when the hub has no
/// account service (no plugin keeps accounts, or the daemon is elevated).
/// The service's files, the folders' repos and the history are read, and
/// the report built, on a blocking thread; the dispatched runs' spend is read
/// beside the live-run folder the daemon follows, none when it follows none.
pub(crate) async fn report(
    hub: &Hub,
    skip: BTreeMap<String, Skip>,
) -> anyhow::Result<Option<CostsReport>> {
    let Some(accounts) = hub.accounts.as_ref() else {
        return Ok(None);
    };
    let service = Arc::clone(accounts.service());
    let repos = hub.state.with_persisted(|state| {
        RegisteredRepos::new(
            state
                .repos
                .iter()
                .map(|repo| (repo.path.as_str(), repo.name.as_str())),
        )
    });
    let live = hub.sessions.snapshots();
    let dirs = hub.dirs.clone();
    let dispatch_live = hub
        .dispatch_runs
        .as_ref()
        .map(|dispatch| dispatch.folder.clone());
    let report = tokio::task::spawn_blocking(move || {
        let mut input = gather(
            service.as_ref(),
            &repos,
            &live,
            &dirs,
            dispatch_live.as_deref(),
        )?;
        input.skip = skip;
        anyhow::Ok(report::build(&input, Local::now().date_naive(), &Local))
    })
    .await
    .context("the costs read stopped")??;
    Ok(Some(report))
}

/// What a report is built from: the service's ledger, weights and
/// dispatched runs' spend, each weight's folder resolved to its repo, and
/// each conversation a live or ended session names. The spend is read beside
/// `dispatch_live`, the live-run folder the daemon follows; a run log that
/// cannot be read is logged and read as no spend.
fn gather(
    service: &dyn AccountsService,
    repos: &RegisteredRepos,
    live: &[SessionSnapshot],
    dirs: &Dirs,
    dispatch_live: Option<&std::path::Path>,
) -> anyhow::Result<ReportInput> {
    let ledger = service
        .share_ledger()
        .context("the share ledger could not be read")?;
    let weights = service
        .usage_weights()
        .context("the usage weights could not be read")?;
    let dispatch = service
        .dispatch_spend(dispatch_live)
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "costs: the dispatched runs' spend could not be read");
            DispatchSpend::default()
        });
    let mut resolver = Resolver {
        repos,
        resolved: HashMap::new(),
    };
    for weight in weights.hours.values().flatten() {
        resolver.repo(&weight.cwd);
    }
    let sessions = sessions(live, &crate::history::read_all(dirs), &mut resolver);
    Ok(ReportInput {
        ledger,
        weights,
        repos: resolver.resolved,
        sessions,
        dispatch,
        skip: BTreeMap::new(),
    })
}

/// Each folder's repo, resolved once.
struct Resolver<'a> {
    repos: &'a RegisteredRepos,
    resolved: HashMap<String, RepoName>,
}

impl Resolver<'_> {
    fn repo(&mut self, cwd: &str) -> RepoName {
        if let Some(repo) = self.resolved.get(cwd) {
            return repo.clone();
        }
        let repo = self.repos.repo_of(cwd);
        self.resolved.insert(cwd.to_owned(), repo.clone());
        repo
    }
}

/// The session of each conversation: the ended sessions' entries, the newest
/// winning, then the live sessions over them.
fn sessions(
    live: &[SessionSnapshot],
    history: &[HistoryEntry],
    resolver: &mut Resolver<'_>,
) -> HashMap<String, SessionLabel> {
    let mut map = HashMap::new();
    // `history::read_all` lists the newest first.
    for entry in history.iter().rev() {
        let Some(conversation) = entry.conversation_id.clone() else {
            continue;
        };
        let repo = match entry.primary_cwd.as_deref().map(|cwd| resolver.repo(cwd)) {
            Some(RepoName::Matched(name)) => Some(name),
            Some(RepoName::Unmatched) | None => None,
        };
        let label = entry.label.clone();
        map.insert(conversation, SessionLabel { label, repo });
    }
    for snapshot in live {
        let Some(conversation) = snapshot.conversation_id.clone() else {
            continue;
        };
        let label = snapshot
            .user_label
            .clone()
            .unwrap_or_else(|| snapshot.label.clone());
        let repo = snapshot
            .members
            .first()
            .map(|member| member.repo_name.clone())
            .filter(|name| !name.is_empty());
        map.insert(conversation, SessionLabel { label, repo });
    }
    map
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;
    use crate::accounts::{Accounts, SharedAccounts};
    use crate::history::test_support::record;
    use agent_api::accounts::{ShareLedger, UsageWeight, UsageWeights};
    use agent_api::{AccountsError, AccountsService, AccountsSnapshot, PollReport, PollScope};
    use chrono::Utc;
    use protocol::{SessionEnd, SessionMode};
    use std::sync::Arc;
    use std::time::Duration;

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

    /// An account service with no share or weights whose spend is one $3
    /// run, read beside the live-run folder it records being given.
    #[derive(Default)]
    struct Spending {
        given: std::sync::Mutex<Vec<Option<std::path::PathBuf>>>,
    }

    impl AccountsService for Spending {
        fn snapshot(&self) -> Result<AccountsSnapshot, AccountsError> {
            Ok(AccountsSnapshot::default())
        }

        fn poll(&self, _scope: PollScope) -> Result<PollReport, AccountsError> {
            Ok(PollReport::default())
        }

        fn begin_shutdown(&self, _bound: Duration) -> bool {
            true
        }

        fn dispatch_spend(
            &self,
            live: Option<&std::path::Path>,
        ) -> Result<agent_api::accounts::DispatchSpend, AccountsError> {
            self.given
                .lock()
                .expect("the record is not poisoned")
                .push(live.map(std::path::Path::to_path_buf));
            let has_log = live
                .and_then(std::path::Path::parent)
                .is_some_and(|dir| dir.join("runs.jsonl").is_file());
            Ok(agent_api::accounts::DispatchSpend {
                label: Some("Provider".to_owned()),
                runs: if has_log {
                    vec![agent_api::accounts::SpendRun {
                        repo: "tulip".to_owned(),
                        at: Utc::now(),
                        usd: 3.0,
                    }]
                } else {
                    Vec::new()
                },
            })
        }
    }

    #[tokio::test]
    async fn the_report_reads_dispatch_spend_beside_the_followed_live_folder() {
        let (mut hub, _scratch) = crate::server::test_support::test_hub("costs-dispatch");
        let home = std::env::temp_dir().join(format!(
            "rt-costs-dispatch-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let folder = home.join("live");
        std::fs::create_dir_all(&folder).expect("the live folder is made");
        std::fs::write(home.join("runs.jsonl"), "{}\n").expect("the run log is written");
        crate::server::test_support::enable_dispatch_runs(&mut hub, folder.clone());
        let service = Arc::new(Spending::default());
        hub.accounts = Some(Accounts::new(Arc::clone(&service) as SharedAccounts));

        let report = report(&hub, BTreeMap::new())
            .await
            .expect("the report runs")
            .expect("the hub has an account service");

        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(
            *service.given.lock().expect("the record is not poisoned"),
            [Some(folder)]
        );
        assert_eq!(report.dispatch_label.as_deref(), Some("Provider"));
        assert_eq!(report.tiles.week.dispatch_usd, 3.0);
    }

    #[tokio::test]
    async fn no_accounts_service_gives_no_report() {
        let (hub, _scratch) = crate::server::test_support::test_hub("costs-none");

        let report = report(&hub, BTreeMap::new())
            .await
            .expect("the report runs");

        assert_eq!(report, None);
    }

    #[tokio::test]
    async fn a_report_names_a_live_session_and_a_history_entry() {
        let (mut hub, _scratch) = crate::server::test_support::test_hub("costs-named");
        let hour = Utc::now().format("%Y-%m-%dT%H:00:00Z").to_string();
        let weight = |conversation: &str, usd: f64| UsageWeight {
            cwd: String::new(),
            conversation: conversation.to_owned(),
            usd,
        };
        let fixed = Fixed {
            ledger: ShareLedger {
                hours: [(hour.clone(), 6.0)].into_iter().collect(),
                ..ShareLedger::default()
            },
            weights: UsageWeights {
                hours: [(
                    hour,
                    vec![
                        weight("c-live", 2.0),
                        weight("c-ended", 1.0),
                        weight("c-unknown", 3.0),
                    ],
                )]
                .into_iter()
                .collect(),
            },
        };
        hub.accounts = Some(Accounts::new(Arc::new(fixed) as SharedAccounts));
        let mut live = record("s-live", SessionMode::Interactive);
        live.user_label = Some("Live work".to_owned());
        live.conversation_id = Some("c-live".to_owned());
        hub.sessions.insert(live);
        let mut ended = record("s-ended", SessionMode::Interactive);
        ended.label = "Ended work".to_owned();
        ended.conversation_id = Some("c-ended".to_owned());
        let entry =
            crate::history::entry_from_record(&ended, SessionEnd::StoppedByUser, Utc::now());
        crate::history::write_if_absent(&hub.dirs, &entry).expect("the history entry is written");

        let report = report(&hub, BTreeMap::new())
            .await
            .expect("the report runs")
            .expect("the hub has an account service");

        let rows: Vec<(&str, f64)> = report
            .by_session
            .week
            .iter()
            .map(|row| (row.label.as_str(), row.share_usd))
            .collect();
        assert_eq!(
            rows,
            [
                ("Live work", 2.0),
                ("Ended work", 1.0),
                (report::OTHER_SESSIONS, 3.0)
            ]
        );
    }
}
