//! The login run's sign-in browser: started once by the daemon, in the
//! account's own profile, and what each end of a run does to the profile map.
use super::*;
use crate::accounts::sign_in_browser::{Browser, BrowserHost, SignInAddress};
use crate::accounts::sign_in_profiles::ProfileFolder;
use agent_api::accounts::LoginBrowser;

const ADDRESS: &str = "https://login.example.com/oauth?state=one";

/// The browser a [`FakeBrowsers`] machine has.
const BROWSER: &str = "msedge";

const FIREFOX: &str = "firefox";

/// What a [`FakeBrowsers`] machine opens pages in.
#[derive(Clone, Copy, Debug, Default)]
enum Finds {
    /// [`BROWSER`].
    #[default]
    Default,
    Firefox,
    Nothing,
}

/// A machine whose browser starts are recorded and noted, never made.
#[derive(Default)]
struct FakeBrowsers {
    /// The browser the machine opens pages in.
    finds: Finds,
    /// Whether the program that hands the address over is missing.
    no_helper: bool,
    /// The browsers whose starts fail.
    broken: Vec<&'static str>,
    /// Whether Edge is installed to fall back on.
    edge: bool,
    /// Each start's profile folder and address.
    starts: Mutex<Vec<(PathBuf, String)>>,
    /// Each start's browser.
    started: Mutex<Vec<String>>,
    noted: Notify,
}

struct Shared(Arc<FakeBrowsers>);

impl BrowserHost for Shared {
    fn helper(&self) -> anyhow::Result<PathBuf> {
        if self.0.no_helper {
            anyhow::bail!("no helper program");
        }
        Ok(PathBuf::from("helper.exe"))
    }

    fn find(&self) -> Option<Browser> {
        let name = match self.0.finds {
            Finds::Default => BROWSER,
            Finds::Firefox => FIREFOX,
            Finds::Nothing => return None,
        };
        Browser::at(PathBuf::from(format!("{name}.exe")))
    }

    fn edge(&self) -> Option<Browser> {
        Browser::at(PathBuf::from("msedge.exe")).filter(|_| self.0.edge)
    }

    fn start(
        &self,
        browser: &Browser,
        folder: &ProfileFolder,
        address: &SignInAddress,
    ) -> std::io::Result<()> {
        if !folder.path.is_dir() {
            return Err(std::io::Error::other("the profile folder was not made"));
        }
        locked(&self.0.starts).push((folder.path.clone(), address.as_str().to_owned()));
        locked(&self.0.started).push(browser.stem().to_owned());
        self.0.noted.notify_one();
        if self.0.broken.contains(&browser.stem()) {
            std::fs::write(folder.path.join("user.js"), "")?;
            return Err(std::io::Error::other("the program is damaged"));
        }
        Ok(())
    }
}

/// A [`Rig`] whose sign-ins open through [`FakeBrowsers`].
struct SignInRig {
    rig: Rig,
    browsers: Arc<FakeBrowsers>,
    sign_in: Arc<SignIn>,
    profiles: PathBuf,
    _scratch: ScratchDir,
}

fn signing_in(tag: &str, browsers: FakeBrowsers) -> SignInRig {
    let scratch = ScratchDir::new(&format!("{tag}-profiles"));
    let profiles = scratch.path().join("sign-in-browsers");
    let browsers = Arc::new(browsers);
    let sign_in = Arc::new(SignIn::new(
        profiles.clone(),
        Box::new(Shared(Arc::clone(&browsers))),
    ));
    let rig = rig_signing_in(tag, None, Some(Arc::clone(&sign_in)));
    *locked(&rig.service.command) = Some(LoginCommand {
        args: vec!["login".to_owned()],
        env: Vec::new(),
        env_remove: Vec::new(),
        browser: Some(LoginBrowser {
            var: "FAKE_BROWSER".to_owned(),
            hosts: vec!["example.com".to_owned()],
        }),
    });
    SignInRig {
        rig,
        browsers,
        sign_in,
        profiles,
        _scratch: scratch,
    }
}

impl SignInRig {
    /// Start a login of `account`; its session id once it runs.
    async fn run(&mut self, account: Option<u32>) -> String {
        let mut rx = self.rig.start_for("l1", account).await;
        let session = started(next_reply(&mut rx).await, "l1");
        assert_eq!(self.rig.login_event().await.0, AccountLoginState::Started);
        session
    }

    /// Hand `address` over as the CLI's browser program does, in `session`'s
    /// scratch folder.
    fn hand_over(&self, session: &str, address: &str) {
        let dir = self.rig.root.join(session);
        std::fs::write(dir.join("address.tmp"), address).expect("the address is written");
        std::fs::rename(dir.join("address.tmp"), dir.join("sign-in-address"))
            .expect("the address is put in place");
    }

    /// Hand [`ADDRESS`] over and wait for the browser's start.
    async fn open(&self, session: &str) {
        self.hand_over(session, ADDRESS);
        tokio::time::timeout(HANG, self.browsers.noted.notified())
            .await
            .expect("hung: the browser was not started");
    }

    fn starts(&self) -> Vec<(PathBuf, String)> {
        locked(&self.browsers.starts).clone()
    }

    /// End `session`'s child with code 0 and wait for the run's end.
    async fn capture(&mut self, session: &str) -> (AccountLoginState, Option<String>) {
        self.rig
            .runner
            .exit(session, ExitFacts::Exited { code: 0 }, &["screen line"]);
        self.end().await
    }

    async fn end(&mut self) -> (AccountLoginState, Option<String>) {
        let (state, _, message) = self.rig.login_event().await;
        (state, message)
    }

    /// Keep a made profile `id` for `account`.
    fn keep(&self, account: u32, id: &str) {
        std::fs::create_dir_all(self.profiles.join(id)).expect("the profile folder is made");
        self.sign_in.profiles.keep(account, id, BROWSER);
    }

    /// The profile kept for `account`.
    fn kept(&self, account: u32) -> Option<String> {
        let folder = self
            .sign_in
            .profiles
            .folder_for(Some(account), BROWSER, "none");
        (!folder.fresh).then_some(folder.id)
    }

    /// Let several looks for an address pass, on the paused clock.
    async fn let_looks_pass(&self) {
        tokio::time::sleep(ADDRESS_LOOK * 10).await;
    }
}

fn failed(message: &str) -> (AccountLoginState, Option<String>) {
    (AccountLoginState::Failed, Some(message.to_owned()))
}

#[tokio::test(start_paused = true)]
async fn login_starts_the_browser_once_for_two_addresses() {
    let mut rig = signing_in("sign-in-once", FakeBrowsers::default());
    let session = rig.run(None).await;
    let scratch = rig.rig.root.join(&session);
    assert_eq!(
        locked(&rig.rig.runner.commands)[0].env,
        [
            ("FAKE_BROWSER".to_owned(), "helper.exe".to_owned()),
            (
                "RUSTLING_TULIP_SIGN_IN_FILE".to_owned(),
                scratch.join("sign-in-address").display().to_string()
            ),
        ]
    );
    assert!(
        !rig.profiles.exists(),
        "no profile before the browser starts"
    );

    rig.open(&session).await;
    rig.hand_over(&session, "https://login.example.com/oauth?state=two");
    rig.let_looks_pass().await;

    assert_eq!(
        rig.starts(),
        [(rig.profiles.join(&session), ADDRESS.to_owned())]
    );
    assert_eq!(rig.rig.slot(), "running");
    assert_eq!(
        rig.capture(&session).await,
        (AccountLoginState::Succeeded, None)
    );
    assert_eq!(
        rig.kept(ADDED),
        Some(session),
        "the new account keeps the profile it signed in with"
    );
    assert!(rig.rig.dirs().is_empty(), "{:?}", rig.rig.dirs());
}

#[tokio::test(start_paused = true)]
async fn login_cancelled_starts_no_browser() {
    let mut rig = signing_in("sign-in-cancelled", FakeBrowsers::default());
    let session = rig.run(None).await;
    let release = rig.rig.runner.hold_stop();
    let _canceller = rig.rig.cancel("c1").await;

    rig.hand_over(&session, ADDRESS);
    rig.let_looks_pass().await;
    drop(release);

    assert_eq!(rig.end().await.0, AccountLoginState::Cancelled);
    assert!(rig.starts().is_empty(), "{:?}", rig.starts());
}

/// An end claimed between the address's read and the start wins.
#[test]
fn a_look_after_the_runs_end_starts_nothing() {
    let scratch = ScratchDir::new("sign-in-late-look");
    let browsers = Arc::new(FakeBrowsers::default());
    let sign_in = Arc::new(SignIn::new(
        scratch.path().join("sign-in-browsers"),
        Box::new(Shared(Arc::clone(&browsers))),
    ));
    let mut cmd = LoginCommand {
        args: Vec::new(),
        env: Vec::new(),
        env_remove: Vec::new(),
        browser: Some(LoginBrowser {
            var: "FAKE_BROWSER".to_owned(),
            hosts: vec!["example.com".to_owned()],
        }),
    };
    let run = SignInRun::prepare(&sign_in, &mut cmd, scratch.path(), "run-1", None)
        .expect("the machine has a browser");
    assert_eq!(run.look(|| true), Look::Waiting);
    std::fs::write(scratch.path().join("sign-in-address"), ADDRESS)
        .expect("the address is written");

    assert_eq!(run.look(|| false), Look::Done);

    assert!(locked(&browsers.starts).is_empty());
}

#[tokio::test(start_paused = true)]
async fn login_with_a_refused_address_fails() {
    let mut rig = signing_in("sign-in-refused", FakeBrowsers::default());
    let session = rig.run(None).await;

    rig.hand_over(&session, "https://example.com.evil.test/oauth");

    assert_eq!(rig.end().await, failed(BROWSER_FAILED));
    assert!(rig.starts().is_empty(), "{:?}", rig.starts());
    assert!(!rig.profiles.exists(), "no profile was made");
    assert!(
        rig.rig.runner.calls().contains(&format!("stop {session}")),
        "the login is stopped: {:?}",
        rig.rig.runner.calls()
    );
    assert_eq!(rig.rig.service.captures(), 0);
    assert_eq!(rig.rig.slot(), "idle");
}

#[tokio::test(start_paused = true)]
async fn login_whose_browser_does_not_start_fails_and_keeps_the_map() {
    let mut rig = signing_in(
        "sign-in-broken",
        FakeBrowsers {
            broken: vec![BROWSER],
            edge: true,
            ..FakeBrowsers::default()
        },
    );
    rig.keep(3, "kept");
    let session = rig.run(Some(3)).await;

    rig.hand_over(&session, ADDRESS);

    assert_eq!(rig.end().await, failed(BROWSER_FAILED));
    assert_eq!(rig.starts().len(), 1, "Edge is not tried twice");
    assert_eq!(rig.kept(3).as_deref(), Some("kept"));
}

#[tokio::test(start_paused = true)]
async fn login_again_opens_the_accounts_own_profile() {
    let mut rig = signing_in("sign-in-again", FakeBrowsers::default());
    rig.keep(3, "kept");
    *locked(&rig.rig.service.accounts) = vec![account(3, false)];
    *locked(&rig.rig.service.captured) = Some(LoginCapture {
        number: 3,
        added: false,
        outcome: LoginCaptureOutcome::Stored,
    });

    let session = rig.run(Some(3)).await;
    rig.open(&session).await;

    assert_eq!(
        rig.starts(),
        [(rig.profiles.join("kept"), ADDRESS.to_owned())]
    );
    assert_eq!(
        rig.capture(&session).await,
        (AccountLoginState::Succeeded, None)
    );
    assert_eq!(*locked(&rig.rig.service.asked), [Some(3)]);
    assert_eq!(*locked(&rig.rig.service.expected), [Some(3)]);
    assert_eq!(rig.kept(3).as_deref(), Some("kept"));
}

#[tokio::test(start_paused = true)]
async fn login_as_another_account_forgets_the_pressed_accounts_profile() {
    let mut rig = signing_in("sign-in-other", FakeBrowsers::default());
    rig.keep(3, "kept");
    rig.keep(4, "other");
    *locked(&rig.rig.service.capture_fails) = Some(AccountsFailure {
        kind: AccountsFailureKind::Refused,
        code: "other_account".to_owned(),
        message: "another account signed in".to_owned(),
    });

    let session = rig.run(Some(3)).await;
    rig.open(&session).await;

    assert_eq!(
        rig.capture(&session).await,
        failed("another account signed in"),
        "the capture's message goes out as it is"
    );
    assert_eq!(rig.kept(3), None);
    assert_eq!(rig.kept(4).as_deref(), Some("other"));
}

#[tokio::test(start_paused = true)]
async fn login_whose_capture_fails_otherwise_keeps_the_map() {
    let mut rig = signing_in("sign-in-capture-fails", FakeBrowsers::default());
    rig.keep(3, "kept");
    *locked(&rig.rig.service.capture_fails) = Some(AccountsFailure {
        kind: AccountsFailureKind::Busy,
        code: "locks_busy".to_owned(),
        message: "a lock was held".to_owned(),
    });

    let session = rig.run(Some(3)).await;
    rig.open(&session).await;

    assert_eq!(rig.capture(&session).await, failed("a lock was held"));
    assert_eq!(rig.kept(3).as_deref(), Some("kept"));
}

#[tokio::test(start_paused = true)]
async fn login_not_stored_fails_and_still_keeps_the_profile() {
    let mut rig = signing_in("sign-in-not-stored", FakeBrowsers::default());
    *locked(&rig.rig.service.accounts) = vec![account(3, true)];
    *locked(&rig.rig.service.captured) = Some(LoginCapture {
        number: 3,
        added: false,
        outcome: LoginCaptureOutcome::InUse,
    });

    let session = rig.run(Some(3)).await;
    rig.open(&session).await;

    assert_eq!(rig.capture(&session).await, failed(NOT_STORED));
    assert_eq!(rig.kept(3), Some(session));
}

#[tokio::test(start_paused = true)]
async fn login_that_opened_no_browser_keeps_no_profile() {
    let mut rig = signing_in("sign-in-unopened", FakeBrowsers::default());
    let session = rig.run(None).await;

    assert_eq!(
        rig.capture(&session).await,
        (AccountLoginState::Succeeded, None)
    );
    assert_eq!(rig.kept(ADDED), None);
}

#[tokio::test(start_paused = true)]
async fn login_of_an_account_removed_meanwhile_keeps_no_profile() {
    let mut rig = signing_in("sign-in-removed-meanwhile", FakeBrowsers::default());
    *locked(&rig.rig.service.captured) = Some(LoginCapture {
        number: 3,
        added: false,
        outcome: LoginCaptureOutcome::Stored,
    });
    let session = rig.run(Some(3)).await;
    rig.open(&session).await;

    assert_eq!(
        rig.capture(&session).await,
        (AccountLoginState::Succeeded, None)
    );
    assert_eq!(rig.kept(3), None, "account 3 is no longer saved");
}

#[tokio::test]
async fn login_without_a_browser_or_helper_runs_as_before() {
    for (tag, browsers) in [
        (
            "sign-in-no-browser",
            FakeBrowsers {
                finds: Finds::Nothing,
                ..FakeBrowsers::default()
            },
        ),
        (
            "sign-in-no-helper",
            FakeBrowsers {
                no_helper: true,
                ..FakeBrowsers::default()
            },
        ),
    ] {
        let mut rig = signing_in(tag, browsers);
        let session = rig.run(None).await;

        let env = locked(&rig.rig.runner.commands)[0].env.clone();
        assert!(env.is_empty(), "{tag}: {env:?}");
        assert_eq!(
            rig.capture(&session).await,
            (AccountLoginState::Succeeded, None),
            "{tag}"
        );
        assert_eq!(rig.kept(ADDED), None, "{tag}");
    }
}

#[tokio::test]
async fn a_removed_account_loses_its_profile() {
    let rig = signing_in("sign-in-remove-account", FakeBrowsers::default());
    *locked(&rig.rig.service.accounts) = vec![account(3, false), account(4, true)];
    rig.keep(3, "kept");
    rig.keep(4, "other");

    let mut rx = rig
        .rig
        .send(ClientMessage::RemoveAccount {
            number: 3,
            request_id: Some("r1".to_owned()),
        })
        .await;

    let reply = next_reply(&mut rx).await;
    assert!(
        matches!(&reply, DaemonMessage::Accounts { accounts, .. } if accounts.len() == 1),
        "{reply:?}"
    );
    assert_eq!(rig.kept(3), None);
    assert_eq!(rig.kept(4).as_deref(), Some("other"));
}

/// The names in the profiles' folder, the map aside.
fn folders(rig: &SignInRig) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(&rig.profiles) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn login_whose_default_browser_does_not_start_opens_edge() {
    let mut rig = signing_in(
        "sign-in-edge-instead",
        FakeBrowsers {
            finds: Finds::Firefox,
            broken: vec![FIREFOX],
            edge: true,
            ..FakeBrowsers::default()
        },
    );
    let session = rig.run(None).await;

    rig.open(&session).await;
    let end = rig.capture(&session).await;

    assert_eq!(end, (AccountLoginState::Succeeded, None));
    assert_eq!(*locked(&rig.browsers.started), [FIREFOX, "msedge"]);
    assert_eq!(rig.kept(ADDED), Some(session.clone()), "the map names Edge");
    assert!(
        !rig.profiles.join(&session).join("user.js").exists(),
        "the failed start left nothing in Edge's profile"
    );

    // From the next login on, the account's own Edge profile is used again.
    *locked(&rig.rig.service.captured) = Some(LoginCapture {
        number: ADDED,
        added: false,
        outcome: LoginCaptureOutcome::Stored,
    });
    let again = rig.run(Some(ADDED)).await;
    rig.open(&again).await;
    assert_eq!(rig.capture(&again).await.0, AccountLoginState::Succeeded);
    assert_eq!(rig.kept(ADDED), Some(session.clone()));
    assert_eq!(folders(&rig), [session]);
}

#[tokio::test(start_paused = true)]
async fn login_whose_browsers_all_fail_leaves_no_new_profile() {
    for (tag, edge, tried) in [
        ("sign-in-no-edge", false, vec![FIREFOX]),
        ("sign-in-edge-fails", true, vec![FIREFOX, "msedge"]),
    ] {
        let mut rig = signing_in(
            tag,
            FakeBrowsers {
                finds: Finds::Firefox,
                broken: vec![FIREFOX, BROWSER],
                edge,
                ..FakeBrowsers::default()
            },
        );
        rig.keep(3, "kept");
        let session = rig.run(Some(3)).await;

        rig.hand_over(&session, ADDRESS);

        assert_eq!(rig.end().await, failed(BROWSER_FAILED), "{tag}");
        assert_eq!(*locked(&rig.browsers.started), tried, "{tag}");
        assert_eq!(folders(&rig), ["kept"], "{tag}");
    }
}

#[tokio::test(start_paused = true)]
async fn login_older_than_the_saved_one_says_so() {
    let mut rig = signing_in("sign-in-older", FakeBrowsers::default());
    *locked(&rig.rig.service.accounts) = vec![account(3, false)];
    *locked(&rig.rig.service.captured) = Some(LoginCapture {
        number: 3,
        added: false,
        outcome: LoginCaptureOutcome::OlderThanStored,
    });

    let session = rig.run(Some(3)).await;
    rig.open(&session).await;

    assert_eq!(rig.capture(&session).await, failed(OLDER_THAN_STORED));
    assert_eq!(rig.kept(3), Some(session));
}

/// The CLI prints the sign-in address on its screen, so where it can name a
/// browser no end carries a screen line, whether or not this machine has one.
#[tokio::test(start_paused = true)]
async fn login_that_can_name_a_browser_never_reports_its_screen() {
    let capture_failure = AccountsFailure {
        kind: AccountsFailureKind::Busy,
        code: "locks_busy".to_owned(),
        message: "a lock was held".to_owned(),
    };
    for finds in [Finds::Default, Finds::Nothing] {
        for (tag, facts, fails, message) in [
            (
                "exit",
                Some(ExitFacts::Exited { code: 3 }),
                None,
                "the login exited with code 3",
            ),
            ("lost", Some(ExitFacts::Abandoned), None, LOST_TERMINAL),
            (
                "capture",
                Some(ExitFacts::Exited { code: 0 }),
                Some(capture_failure.clone()),
                "a lock was held",
            ),
            ("timeout", None, None, TIMED_OUT),
        ] {
            let mut rig = signing_in(
                &format!("sign-in-screen-{tag}-{finds:?}"),
                FakeBrowsers {
                    finds,
                    ..FakeBrowsers::default()
                },
            );
            *locked(&rig.rig.service.capture_fails) = fails;
            let session = rig.run(None).await;

            match facts {
                Some(facts) => rig.rig.runner.exit(&session, facts, &[ADDRESS]),
                None => tokio::time::advance(LOGIN_TIMEOUT).await,
            }

            assert_eq!(rig.end().await, failed(message), "{tag}, {finds:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn login_whose_capture_stops_never_reports_its_screen() {
    let mut rig = signing_in("sign-in-capture-stops", FakeBrowsers::default());
    rig.rig
        .service
        .capture_panics
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let session = rig.run(None).await;

    assert_eq!(rig.capture(&session).await, failed(CAPTURE_STOPPED));
}

/// A removal that fails halfway has dropped the account all the same.
#[tokio::test]
async fn a_failed_removal_forgets_only_an_account_that_is_gone() {
    for (tag, drops, unreadable, kept) in [
        ("halfway", true, false, None),
        ("before", false, false, Some("kept")),
        ("unreadable", true, true, Some("kept")),
    ] {
        let rig = signing_in(&format!("sign-in-remove-{tag}"), FakeBrowsers::default());
        *locked(&rig.rig.service.accounts) = vec![account(3, false)];
        *locked(&rig.rig.service.remove_fails) = Some(drops);
        rig.rig
            .service
            .unreadable
            .store(unreadable, std::sync::atomic::Ordering::SeqCst);
        rig.keep(3, "kept");

        let mut rx = rig
            .rig
            .send(ClientMessage::RemoveAccount {
                number: 3,
                request_id: Some("r1".to_owned()),
            })
            .await;

        let reply = next_reply(&mut rx).await;
        assert!(matches!(&reply, DaemonMessage::Error { .. }), "{reply:?}");
        assert_eq!(rig.kept(3).as_deref(), kept, "{tag}");
    }
}

#[test]
fn the_start_up_sweep_asks_the_store_which_accounts_are_saved() {
    let rig = signing_in("sign-in-sweep-store", FakeBrowsers::default());
    let service = &rig.rig.service;
    *locked(&service.accounts) = vec![account(3, false)];
    rig.keep(3, "saved");
    rig.keep(4, "removed");
    service
        .unreadable
        .store(true, std::sync::atomic::Ordering::SeqCst);
    rig.sign_in.sweep(service.as_ref());
    assert_eq!(rig.kept(4).as_deref(), Some("removed"));

    service
        .unreadable
        .store(false, std::sync::atomic::Ordering::SeqCst);
    rig.sign_in.sweep(service.as_ref());

    assert_eq!(rig.kept(4), None);
    assert_eq!(folders(&rig), ["saved"]);
}
