//! The variables the store's `sessions` settings add to a new session.

use agent_api::ResolvedRows;
use claude_accounts::{AccountsRoot, Settings};

/// Claude Code's own off switch for the dialog it stops at when a session
/// belongs to another account than the live login.
pub(crate) const DISABLE_DIALOG_VAR: &str = "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG";

/// The variables the settings in `root` add to a session with the
/// environment `rows`: [`DISABLE_DIALOG_VAR`] while sessions go on under
/// another account, unless a row names it. A missing file adds none; one that
/// does not read is logged and adds none. The store is not opened, since
/// opening may create it.
pub(super) fn session_env(root: &AccountsRoot, rows: &ResolvedRows) -> Vec<(String, String)> {
    let settings = match Settings::read(&root.settings()) {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(
                %error,
                "the account settings could not be read; the session gets none of their variables"
            );
            return Vec::new();
        }
    };
    if !settings.sessions.continue_across_accounts || rows.contains(DISABLE_DIALOG_VAR) {
        return Vec::new();
    }
    vec![(DISABLE_DIALOG_VAR.to_owned(), "1".to_owned())]
}
