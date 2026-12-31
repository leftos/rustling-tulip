//! A login captured from a scratch dir against the account it is already stored as: whether that account is in use, and
//! whether the new login replaces the stored copy.

use super::*;

/// Account 1's new login from a scratch dir, by the store's active account and the login Claude Code is logged in as:
/// either one being account 1 keeps its stored copy.
#[test]
fn capture_from_a_scratch_dir_leaves_an_account_in_use_alone() {
    let one = Identity::new(ONE, ONE_ORG);
    let two = Identity::new(TWO, "");
    let stranger = Identity::new(ONE, THREE_ORG);
    for (tag, active, live, kind) in [
        ("both", 1, Some(&one), CaptureKind::InUse),
        ("live_only", 2, Some(&one), CaptureKind::InUse),
        ("live_other", 2, Some(&two), CaptureKind::Refreshed),
        (
            "live_not_stored",
            2,
            Some(&stranger),
            CaptureKind::Refreshed,
        ),
        ("no_live", 2, None, CaptureKind::Refreshed),
        ("active_only", 1, None, CaptureKind::InUse),
    ] {
        let later = credential(
            "fake-access-one-new",
            Some("fake-refresh-one-new"),
            AFTER_FIXTURE_MS,
        );
        let rig = logged_in_as_one(&format!("capture_in_use_{tag}"), &later);
        rig.scratch.set_active(active);

        let captured = capture_live_login(&rig.context(), CaptureSource::Scratch { live }, Some(1))
            .expect("the capture answers");

        assert_eq!(captured, outcome(kind, 1, ONE), "{tag}");
        let holds = if kind == CaptureKind::InUse {
            fixture_credential_one()
        } else {
            later
        };
        assert_eq!(stored(&rig, 1), Some(holds), "{tag}");
        assert_eq!(accounts_json(&rig)["active"], json!(active), "{tag}");
    }
}

/// A credential of account 1 whose access token lapses at `expires` and whose login lapses at `login_ends`, if known.
fn dated(name: &str, expires: i64, login_ends: Option<i64>) -> String {
    let text = credential(
        &format!("fake-access-{name}"),
        Some(&format!("fake-refresh-{name}")),
        expires,
    );
    let mut value: Value = serde_json::from_str(&text).expect("a credential is JSON");
    if let Some(ends) = login_ends {
        value["claudeAiOauth"]["refreshTokenExpiresAt"] = json!(ends);
    }
    value.to_string()
}

/// A login from a scratch dir was made just now, so it replaces the stored copy whatever either one's dates say.
#[test]
fn capture_from_a_scratch_dir_takes_the_new_login_whatever_its_end() {
    let (early, late) = (ms_after(3600), ms_after(7200));
    let (old, new) = (ms_after(1_000_000), ms_after(2_000_000));
    let live = CaptureSource::Live;
    // Each case: the source, then the stored and the captured copy's (access token end, login end).
    for (tag, source, before, after, kind) in [
        (
            "newer",
            SCRATCH,
            (late, Some(old)),
            (early, Some(new)),
            CaptureKind::Refreshed,
        ),
        (
            "older",
            SCRATCH,
            (early, Some(new)),
            (late, Some(old)),
            CaptureKind::Refreshed,
        ),
        (
            "equal_later",
            SCRATCH,
            (early, Some(old)),
            (late, Some(old)),
            CaptureKind::Refreshed,
        ),
        (
            "equal_earlier",
            SCRATCH,
            (late, Some(old)),
            (early, Some(old)),
            CaptureKind::Refreshed,
        ),
        (
            "stored_lacks",
            SCRATCH,
            (late, None),
            (early, Some(new)),
            CaptureKind::Refreshed,
        ),
        (
            "login_lacks",
            SCRATCH,
            (early, Some(new)),
            (late, None),
            CaptureKind::Refreshed,
        ),
        (
            "neither",
            SCRATCH,
            (early, None),
            (late, None),
            CaptureKind::Refreshed,
        ),
        (
            "same_lineage",
            SCRATCH,
            (early, Some(old)),
            (late, Some(new)),
            CaptureKind::Unchanged,
        ),
        (
            "live_newer",
            live,
            (late, Some(old)),
            (early, Some(new)),
            CaptureKind::Kept,
        ),
        (
            "live_older",
            live,
            (early, Some(new)),
            (late, Some(old)),
            CaptureKind::Refreshed,
        ),
    ] {
        let before = dated("before", before.0, before.1);
        // The same lineage row's login holds the stored copy's refresh token.
        let name = if tag == "same_lineage" {
            "before"
        } else {
            "after"
        };
        let after = dated(name, after.0, after.1);
        let rig = logged_in_as_one(&format!("capture_login_end_{tag}"), &after);
        rig.scratch.set_active(2);
        crate::support::put_credentials(&rig.scratch.root(), &before);

        let captured =
            capture_live_login(&rig.context(), source, None).expect("the capture answers");

        assert_eq!(captured, outcome(kind, 1, ONE), "{tag}");
        let holds = if matches!(kind, CaptureKind::Kept | CaptureKind::Unchanged) {
            before
        } else {
            after
        };
        assert_eq!(stored(&rig, 1), Some(holds), "{tag}");
    }
}
