//! The variables the store's `sessions` settings add to a new session.

use agent_api::{AccountsService, AutoSwitchRules, ResolvedRows};

use crate::{scratch, service, two_accounts};

/// Claude Code's off switch for the dialog it stops at when a session belongs
/// to another account.
const DIALOG_VAR: &str = "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG";

fn rows(pairs: &[(&str, &str)]) -> ResolvedRows {
    ResolvedRows::new(
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    )
}

/// Sets whether sessions go on under another account; whether that changed
/// the settings.
fn set(service: &dyn AccountsService, on: bool) -> bool {
    service
        .set_auto_switch_rules(AutoSwitchRules {
            continue_across_accounts: Some(on),
            ..AutoSwitchRules::default()
        })
        .expect("the setting is written")
}

/// The setting as the snapshot reports it.
fn reported(service: &dyn AccountsService) -> bool {
    service
        .snapshot()
        .expect("the store reads")
        .auto
        .expect("the snapshot carries the auto-switch state")
        .continue_across_accounts
}

fn dialog_off() -> Vec<(String, String)> {
    vec![(DIALOG_VAR.to_owned(), "1".to_owned())]
}

#[test]
fn session_env_follows_the_setting() {
    let service = two_accounts(&scratch("session_env_follows_the_setting"));
    let none = rows(&[]);
    assert_eq!(service.session_env(&none), Vec::new(), "off by default");
    assert!(!reported(&*service));

    assert!(set(&*service, true));
    assert_eq!(service.session_env(&none), dialog_off());
    assert!(reported(&*service));

    assert!(set(&*service, false));
    assert_eq!(service.session_env(&none), Vec::new());
    assert!(!reported(&*service));
}

#[test]
fn session_env_leaves_the_variable_to_a_row_that_names_it() {
    let service = two_accounts(&scratch("session_env_leaves_the_variable_to_a_row"));
    set(&*service, true);

    let lower = DIALOG_VAR.to_lowercase();
    for name in [DIALOG_VAR, lower.as_str()] {
        assert_eq!(
            service.session_env(&rows(&[(name, "0")])),
            Vec::new(),
            "{name}"
        );
    }
    assert_eq!(
        service.session_env(&rows(&[("RT_OTHER", "0")])),
        dialog_off(),
        "a row with another name leaves it set"
    );
}

#[test]
fn session_env_without_a_settings_file_is_empty_and_makes_no_store() {
    let root = scratch("session_env_without_a_settings_file").join("missing");

    assert_eq!(service(root.clone()).session_env(&rows(&[])), Vec::new());
    assert!(!root.join("settings.json").exists());
}

#[test]
fn session_env_with_a_corrupt_settings_file_is_empty() {
    let dir = scratch("session_env_with_a_corrupt_settings_file");
    let service = two_accounts(&dir);
    set(&*service, true);
    assert_eq!(service.session_env(&rows(&[])), dialog_off());

    std::fs::write(dir.join("accounts").join("settings.json"), "{\"sessions\":")
        .expect("settings.json can be written");

    assert_eq!(service.session_env(&rows(&[])), Vec::new());
}

#[test]
fn setting_the_same_continue_value_again_changes_nothing() {
    let service = two_accounts(&scratch("setting_the_same_continue_value_again"));

    assert!(!set(&*service, false), "off is the default");
    assert!(set(&*service, true));
    assert!(!set(&*service, true));
}
