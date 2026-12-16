//! A dialog locked to a target or to a tab.

use super::*;

#[test]
fn locked_target_shows_alone_and_ignores_target_presses() {
    let setup = locked_setup(Lock::for_target(Target::repo(&HostKey::Local, "r2")));
    let mut form = setup.open(&mut BranchCache::default()).0;
    assert!(form.target_locked());
    assert_eq!(form.shown_targets(), [Target::repo(&HostKey::Local, "r2")]);
    assert!(
        !form
            .controls()
            .iter()
            .any(|c| matches!(c, Control::Target(_))),
        "the locked chip is out of the ring"
    );
    press(&mut form, &Control::TargetField);
    assert!(!form.target_list_open(), "a locked target opens no list");
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r1")),
    );
    assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r2"));
    let mut unknown = setup;
    unknown.lock = Some(Lock::for_target(Target::repo(&HostKey::Local, "gone")));
    assert!(
        SpawnForm::open(
            FormInputs {
                hosts: vec![this_pc(unknown.repos.clone(), Vec::new())],
                focused: None,
                tabs: TabChoices::default(),
                lock: unknown.lock.clone(),
                preselected: None,
            },
            &mut BranchCache::default(),
            Instant::now(),
        )
        .is_none(),
        "an unregistered locked target opens nothing"
    );
}

#[test]
fn a_pinless_lock_shows_only_its_target() {
    let setup = locked_setup(Lock::for_target(Target::repo(&HostKey::Local, "r2")));
    let form = setup.open(&mut BranchCache::default()).0;
    assert!(form.target_locked());
    assert_eq!(form.shown_targets(), [Target::repo(&HostKey::Local, "r2")]);
    assert_eq!(form.mode(), WorktreeMode::New, "no worktree is pinned");
    assert_eq!(form.existing_selected(), None);
}

#[test]
fn a_target_lock_locks_only_the_target() {
    let mut setup = locked_setup(Lock::for_target(Target::repo(&HostKey::Local, "r2")));
    setup.tabs = tabs(Some("t1"), &["t2"]);
    let form = setup.open(&mut BranchCache::default()).0;
    assert!(form.target_locked(), "the target cannot change");
    assert_eq!(form.open_in_locked(), None, "the placement stays free");
    assert_eq!(form.open_in(), &OpenChoice::CurrentTab);
    assert!(
        form.controls()
            .iter()
            .any(|control| matches!(control, Control::OpenIn(_))),
        "the Open-in ring stays"
    );
    assert_eq!(form.build_request().1, OpenIn::CurrentTab("t1".to_owned()));
}

#[test]
fn a_tab_lock_fixes_placement_to_that_tab() {
    let mut setup = Setup::repos(vec![repo("r1"), repo("r2")]);
    setup.tabs = tabs(Some("t1"), &["t2"]);
    setup.lock = Some(Lock::for_tab("t2".to_owned()));
    let form = setup.open(&mut BranchCache::default()).0;
    assert_eq!(form.open_in_locked(), Some("t2"));
    assert_eq!(form.open_in(), &OpenChoice::Tab("t2".to_owned()));
    assert_eq!(form.build_request().1, OpenIn::Tab("t2".to_owned()));
    assert!(
        !form
            .controls()
            .iter()
            .any(|control| matches!(control, Control::OpenIn(_))),
        "the placement cannot change"
    );

    let mut active = Setup::repos(vec![repo("r1")]);
    active.tabs = tabs(Some("t1"), &["t2"]);
    active.lock = Some(Lock::for_tab("t1".to_owned()));
    let form = active.open(&mut BranchCache::default()).0;
    assert_eq!(form.open_in_locked(), Some("t1"));
    assert_eq!(
        form.open_in(),
        &OpenChoice::Tab("t1".to_owned()),
        "a locked active tab is named, not Current tab"
    );
}

#[test]
fn a_tab_lock_keeps_the_target_picker_free() {
    let mut setup = Setup::repos(vec![repo("r1"), repo("r2")]);
    setup.tabs = tabs(Some("t1"), &["t2"]);
    setup.lock = Some(Lock::for_tab("t2".to_owned()));
    let mut form = setup.open(&mut BranchCache::default()).0;
    assert!(!form.target_locked(), "the target can still change");
    assert_eq!(
        form.shown_targets(),
        [
            Target::repo(&HostKey::Local, "r1"),
            Target::repo(&HostKey::Local, "r2")
        ]
    );
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r2")),
    );
    assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r2"));
}

#[test]
fn a_closed_locked_tab_falls_back_to_the_current_tab() {
    let mut setup = Setup::repos(vec![repo("r1")]);
    setup.tabs = tabs(Some("t1"), &["t2"]);
    setup.lock = Some(Lock::for_tab("t2".to_owned()));
    let mut form = setup.open(&mut BranchCache::default()).0;
    form.set_tabs(tabs(Some("t3"), &[]));
    assert_eq!(form.open_in_locked(), None, "the lock goes with its tab");
    assert_eq!(form.open_in(), &OpenChoice::CurrentTab);
    assert_eq!(form.build_request().1, OpenIn::CurrentTab("t3".to_owned()));
}

#[test]
fn a_tab_only_lock_still_opens_with_repos() {
    let lock = Lock::for_tab("t2".to_owned());
    assert_eq!(
        lock.unregistered(&[repo("r1")], &[]),
        None,
        "a tab-only lock is always registered"
    );
    let mut setup = Setup::repos(vec![repo("r1")]);
    setup.tabs = tabs(Some("t1"), &["t2"]);
    setup.lock = Some(lock);
    let form = setup.open(&mut BranchCache::default()).0;
    assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r1"));
    assert_eq!(form.open_in_locked(), Some("t2"));
}
