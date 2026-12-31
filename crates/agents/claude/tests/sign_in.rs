//! The plugin's snapshot carries when each saved sign-in lapses.

#![cfg(accounts_locks)]
#![expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]

use std::path::{Path, PathBuf};

use agent_api::{AccountsConfig, Agent};
use chrono::{DateTime, Utc};
use claude_accounts::{AccountLock, AccountsRoot, CredentialBlob, Store};
use serde_json::json;

/// A private scratch folder for this test, emptied first.
fn scratch(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("agent-claude-sign-in")
        .join(test);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("the test's old folder can be removed");
    }
    std::fs::create_dir_all(&dir).expect("the test's folder can be made");
    make_private(&dir);
    if cfg!(unix) {
        std::fs::canonicalize(&dir).expect("the test's folder has a real path")
    } else {
        dir
    }
}

#[cfg(windows)]
fn make_private(dir: &Path) {
    let whoami = std::process::Command::new("whoami")
        .output()
        .expect("whoami can be started");
    let user = String::from_utf8(whoami.stdout).expect("whoami prints text");
    let output = std::process::Command::new("icacls")
        .arg(dir)
        .args([
            "/inheritance:r",
            "/grant:r",
            &format!("{}:(OI)(CI)F", user.trim()),
        ])
        .output()
        .expect("icacls can be started");
    assert!(output.status.success(), "icacls failed");
}

#[cfg(unix)]
fn make_private(dir: &Path) {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .expect("the folder can be made private");
}

/// Off Windows makes the store's folders and files owner-only, as the store
/// makes its own.
fn restrict(root: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let metadata = std::fs::symlink_metadata(root).expect("a store entry is read");
        let mode = if metadata.is_dir() { 0o700 } else { 0o600 };
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode))
            .expect("a store entry can be made private");
        if metadata.is_dir() {
            for entry in std::fs::read_dir(root).expect("a store folder lists") {
                restrict(&entry.expect("a store entry can be read").path());
            }
        }
    }
    #[cfg(not(unix))]
    let _ = root;
}

/// A store holding accounts 1 to 3: 1 with a credential lapsing at
/// `LAPSES_MS`, 2 with a credential file that does not open and 3 with a
/// credential that names no lapse.
fn store(dir: &Path) -> PathBuf {
    let root = store_of(dir, &[], &[(1, Some(LAPSES_MS)), (3, None)]);
    let broken = AccountsRoot::new(root.clone()).credential_path(2);
    std::fs::write(&broken, b"not a sealed file").expect("the broken file is written");
    restrict(&root);
    root
}

/// A store holding accounts 1 (in use) to 3, those in `disabled` out of
/// rotation, with a credential for each of `credentials` lapsing at its time.
fn store_of(dir: &Path, disabled: &[u32], credentials: &[(u32, Option<i64>)]) -> PathBuf {
    let root = dir.join("accounts");
    std::fs::create_dir_all(root.join("cache")).expect("the store folders can be made");
    let record = |number: u32| {
        json!({
            "email": format!("user{number}@example.com"),
            "uuid": format!("00000000-0000-4000-8000-00000000000{number}"),
            "added": "2026-09-01T10:00:00Z",
            "disabled": disabled.contains(&number)
        })
    };
    let accounts = json!({
        "schemaVersion": 1,
        "order": [1, 2, 3],
        "active": 1,
        "accounts": {"1": record(1), "2": record(2), "3": record(3)}
    });
    std::fs::write(root.join("accounts.json"), accounts.to_string())
        .expect("accounts.json can be written");
    restrict(&root);
    let place = AccountsRoot::new(root.clone());
    let opened = Store::open(place.clone()).expect("the scratch store opens");
    let lock = AccountLock::acquire(&place).expect("the account lock is free");
    for &(number, lapses) in credentials {
        let mut oauth = json!({
            "accessToken": "fake-access",
            "refreshToken": "fake-refresh",
            "expiresAt": 4_102_444_800_000_u64,
        });
        if let Some(lapses) = lapses {
            oauth["refreshTokenExpiresAt"] = json!(lapses);
        }
        let credential = json!({ "claudeAiOauth": oauth });
        opened
            .write_credentials(&lock, number, &CredentialBlob::new(credential.to_string()))
            .expect("the credential is written");
    }
    restrict(&root);
    root
}

const LAPSES_MS: i64 = 1_798_000_000_000;

/// Each account's number and sign-in end in the snapshot of the store at
/// `root`.
fn ends_of(dir: &Path, root: PathBuf) -> Vec<(u32, Option<DateTime<Utc>>)> {
    let mut cfg = AccountsConfig::new(root);
    cfg.agent_home = Some(dir.join("claude"));
    let service = Agent::accounts(&agent_claude::CLAUDE, &cfg).expect("the plugin keeps accounts");
    let snapshot = service.snapshot().expect("the store reads");
    snapshot
        .accounts
        .iter()
        .map(|row| (row.number, row.sign_in_ends_at))
        .collect()
}

#[test]
fn the_account_in_use_and_out_of_rotation_has_no_sign_in_end() {
    let dir = scratch("the_account_in_use_and_out_of_rotation_has_no_sign_in_end");
    let credentials = [
        (1, Some(LAPSES_MS)),
        (2, Some(LAPSES_MS)),
        (3, Some(LAPSES_MS)),
    ];

    let ends = ends_of(&dir, store_of(&dir, &[1, 2], &credentials));

    let lapses = DateTime::from_timestamp_millis(LAPSES_MS);
    assert_eq!(ends, [(1, None), (2, lapses), (3, lapses)]);
}

#[test]
fn the_snapshot_says_when_each_saved_sign_in_lapses() {
    let dir = scratch("the_snapshot_says_when_each_saved_sign_in_lapses");

    let ends = ends_of(&dir, store(&dir));

    let lapses = DateTime::from_timestamp_millis(LAPSES_MS);
    assert_eq!(ends, [(1, lapses), (2, None), (3, None)]);
}
