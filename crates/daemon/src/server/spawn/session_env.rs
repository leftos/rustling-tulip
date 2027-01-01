//! The variables the host's account service adds to its own agent's sessions.

use crate::server::Hub;
use agent_api::{EnvPlan, ResolvedRows};
use protocol::AgentId;
use std::sync::Arc;
use tracing::warn;

/// Adds to `plan`, the environment plan of a session of `agent` with the rows
/// `rows`, the variables the host's account service gives its agent's
/// sessions; one the plan sets already keeps the plan's value. Another agent's
/// session, or a host with no account service, gets none, and a failure is
/// logged, never the spawn's. The service reads its settings from disk, so it
/// runs off the async threads.
pub(super) async fn add_to_plan(
    hub: &Hub,
    agent: &AgentId,
    rows: &ResolvedRows,
    plan: &mut EnvPlan,
) {
    let Some(accounts) = hub
        .accounts
        .as_ref()
        .filter(|accounts| accounts.agent() == Some(agent))
    else {
        return;
    };
    let (service, rows) = (Arc::clone(accounts.service()), rows.clone());
    let added = match tokio::task::spawn_blocking(move || service.session_env(&rows)).await {
        Ok(added) => added,
        Err(err) => {
            warn!(error = %err, "the account service's session variables were not added");
            return;
        }
    };
    for (name, value) in added {
        if !plan
            .set
            .iter()
            .any(|(set, _)| set.eq_ignore_ascii_case(&name))
        {
            plan.set.push((name, value));
        }
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests assert preconditions with expect")]
mod tests {
    use super::super::spawn_session;
    use super::*;
    use crate::accounts::Accounts;
    use crate::server::child_env_probe;
    use crate::server::test_support::{env, env_ref_repo_hub, env_spawn};
    use agent_api::accounts::{AccountsError, AccountsSnapshot, PollReport, PollScope};
    use protocol::{SessionMode, SpawnTarget, WorktreeReusePolicy};
    use std::time::Duration;

    /// The variable the fake service gives a session.
    const ADDED: &str = "RT_ACCOUNT_SETTING";

    /// An account service that gives each session [`ADDED`] while `on`, unless
    /// a row names it.
    struct Settings {
        on: bool,
    }

    impl agent_api::AccountsService for Settings {
        fn snapshot(&self) -> Result<AccountsSnapshot, AccountsError> {
            Ok(AccountsSnapshot::default())
        }

        fn poll(&self, _scope: PollScope) -> Result<PollReport, AccountsError> {
            Ok(PollReport {
                snapshot: AccountsSnapshot::default(),
                next_poll_in: None,
            })
        }

        fn begin_shutdown(&self, _bound: Duration) -> bool {
            true
        }

        fn session_env(&self, rows: &ResolvedRows) -> Vec<(String, String)> {
            if self.on && !rows.contains(ADDED) {
                env(&[(ADDED, "1")])
            } else {
                Vec::new()
            }
        }
    }

    /// The value of [`ADDED`] a `mode` session with `rows` gets on a host
    /// whose account service keeps `agent`'s accounts, its setting `on`.
    async fn added(
        tag: &str,
        (agent, on): (AgentId, bool),
        mode: SessionMode,
        rows: &[(&str, &str)],
    ) -> Option<String> {
        let (mut hub, _scratch, _repo) = env_ref_repo_hub(tag);
        hub.accounts = Some(Accounts::for_agent(Arc::new(Settings { on }), agent));
        let target = SpawnTarget::Single {
            repo_id: "r1".to_owned(),
            branch_name: "main".to_owned(),
            base_branch: None,
            use_worktree: false,
            checkout_strategy: None,
            worktree_reuse: WorktreeReusePolicy::Reuse,
            existing_worktree: None,
        };
        let mut rows = env(rows);
        let prompt = (mode == SessionMode::Headless).then(|| "hello".to_owned());
        if mode == SessionMode::Headless {
            // A headless run starts the agent's own program, with no tracer to
            // fail first: a value no process can be started with keeps the
            // test from running the one installed here.
            rows.push(("RT_UNSTARTABLE".to_owned(), "\0".to_owned()));
        }
        let mut request = env_spawn(target, mode, rows, None);
        request.initial_prompt = prompt;
        let _ = child_env_probe::take();
        spawn_session(&hub, request, None, false)
            .await
            .expect_err("nothing can start");
        let child = child_env_probe::take().expect("a spawn spec's env was built");
        let values: Vec<String> = child
            .into_iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(ADDED))
            .map(|(_, value)| value)
            .collect();
        assert!(values.len() <= 1, "the name is set once: {values:?}");
        values.into_iter().next()
    }

    fn own_agent() -> AgentId {
        agent_registry::default_agent()
    }

    #[tokio::test]
    async fn every_kind_of_session_gets_the_account_services_variables() {
        for mode in [
            SessionMode::Interactive,
            SessionMode::Headless,
            SessionMode::PlainShell,
        ] {
            assert_eq!(
                added("session-env-on", (own_agent(), true), mode, &[]).await,
                Some("1".to_owned()),
                "{mode:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_service_with_nothing_to_add_leaves_the_env_alone() {
        let mode = SessionMode::Interactive;

        let value = added("session-env-off", (own_agent(), false), mode, &[]).await;

        assert_eq!(value, None);
    }

    #[tokio::test]
    async fn another_agents_session_gets_none_of_the_variables() {
        let service = (AgentId("other".to_owned()), true);

        let value = added("session-env-other", service, SessionMode::Interactive, &[]).await;

        assert_eq!(value, None);
    }

    #[tokio::test]
    async fn an_env_row_wins_over_the_account_services_variable() {
        let rows = [("rt_account_setting", "0")];
        let mode = SessionMode::Interactive;

        let value = added("session-env-row", (own_agent(), true), mode, &rows).await;

        assert_eq!(value.as_deref(), Some("0"));
    }
}
