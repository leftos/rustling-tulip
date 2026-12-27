//! Attention and unseen marks, the agent-up cache, container folds, and the
//! fold, sections and width of the panel.

use super::*;

fn attention_of(model: &SidebarModel, id: &str) -> bool {
    model
        .containers()
        .iter()
        .flat_map(|c| c.leaves.iter())
        .find(|l| l.id == id)
        .is_some_and(|l| l.attention)
}

#[test]
fn attention_message_flags_the_session() {
    let mut model = model_with(vec![in_repo("a", "r1")]);
    assert!(!attention_of(&model, "a"));
    flag(&mut model, "a");
    assert!(attention_of(&model, "a"));
}

#[test]
fn calm_status_update_clears_attention() {
    // (status, exit code, abandoned, mark cleared)
    for (status, exit_code, abandoned, cleared) in [
        (SessionStatus::Working, None, false, true),
        (SessionStatus::Idle, None, false, true),
        (SessionStatus::Spawning, None, false, true),
        (SessionStatus::AwaitingInput, None, false, false),
        // A self-exit carries its exit code and keeps the mark.
        (SessionStatus::Stopped, Some(1), false, false),
        // A stop the owner asked for has no exit code and drops it.
        (SessionStatus::Stopped, None, false, true),
        // An abandoned session keeps its Error mark.
        (SessionStatus::Stopped, None, true, false),
        (SessionStatus::Error, None, false, false),
    ] {
        let mut model = model_with(vec![in_repo("a", "r1")]);
        flag(&mut model, "a");
        let mut updated = in_repo("a", "r1");
        updated.status = status;
        updated.exit_code = exit_code;
        updated.is_abandoned = abandoned;
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionUpdated {
                session: updated,
                request_id: None,
            },
        );
        assert_eq!(
            attention_of(&model, "a"),
            !cleared,
            "status {status:?}, exit {exit_code:?}, abandoned {abandoned}"
        );
    }
}

#[test]
fn a_parked_waiting_session_loses_its_mark() {
    let mut waiting = in_repo("a", "r1");
    waiting.status = SessionStatus::AwaitingInput;
    let mut model = model_with(vec![waiting]);
    flag(&mut model, "a");
    assert!(attention_of(&model, "a"), "the waiting session is marked");
    let mut parked = in_repo("a", "r1");
    parked.status = SessionStatus::Stopped;
    parked.is_inactive = true;
    parked.exit_code = None;
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionUpdated {
            session: parked,
            request_id: None,
        },
    );
    assert!(!attention_of(&model, "a"), "the park drops the mark");
}

#[test]
fn a_session_list_marks_a_live_waiting_session_and_its_container() {
    let mut waiting = in_repo("a", "r1");
    waiting.status = SessionStatus::AwaitingInput;
    let model = model_with(vec![waiting]);
    assert!(attention_of(&model, "a"), "the listed leaf is marked");
    assert!(
        model.containers().first().is_some_and(|c| c.attention),
        "the mark rolls up to its container"
    );
}

#[test]
fn a_session_list_keeps_a_parked_or_abandoned_waiting_sessions_mark() {
    let mut parked = in_repo("a", "r1");
    parked.status = SessionStatus::AwaitingInput;
    parked.is_inactive = true;
    let mut abandoned = in_repo("a", "r1");
    abandoned.status = SessionStatus::AwaitingInput;
    abandoned.is_abandoned = true;
    for (state, waiting) in [("parked", parked), ("abandoned", abandoned)] {
        let quiet = model_with(vec![waiting.clone()]);
        assert!(
            !attention_of(&quiet, "a"),
            "{state}: an unmarked session stays unmarked"
        );
        let mut marked = model_with(vec![in_repo("a", "r1")]);
        flag(&mut marked, "a");
        marked.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![waiting],
            },
        );
        assert!(
            attention_of(&marked, "a"),
            "{state}: a marked session keeps its mark"
        );
    }
}

#[test]
fn a_session_list_clears_a_settled_sessions_mark() {
    for status in [
        SessionStatus::Working,
        SessionStatus::Idle,
        SessionStatus::Spawning,
    ] {
        let mut calm = in_repo("a", "r1");
        calm.status = status;
        let mut model = model_with(vec![in_repo("a", "r1")]);
        flag(&mut model, "a");
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![calm],
            },
        );
        assert!(!attention_of(&model, "a"), "{status:?} clears the mark");
    }
}

#[test]
fn a_session_list_keeps_a_stopped_or_failed_sessions_mark() {
    for status in [SessionStatus::Stopped, SessionStatus::Error] {
        let mut ended = in_repo("a", "r1");
        ended.status = status;
        ended.exit_code = Some(1);
        let quiet = model_with(vec![ended.clone()]);
        assert!(
            !attention_of(&quiet, "a"),
            "{status:?}: an unmarked session stays unmarked"
        );
        let mut marked = model_with(vec![in_repo("a", "r1")]);
        flag(&mut marked, "a");
        marked.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![ended],
            },
        );
        assert!(
            attention_of(&marked, "a"),
            "{status:?}: a marked session keeps its mark"
        );
    }
}

#[test]
fn an_owners_stop_drops_the_mark_by_update_and_by_list() {
    // (status, exit code, abandoned, parked, mark cleared)
    for (status, exit_code, abandoned, parked, cleared) in [
        (SessionStatus::Stopped, None, false, false, true),
        (SessionStatus::Stopped, Some(0), false, false, false),
        (SessionStatus::Stopped, Some(143), false, false, false),
        (SessionStatus::Stopped, Some(1), false, true, true),
        (SessionStatus::Stopped, None, true, false, false),
        (SessionStatus::AwaitingInput, None, false, false, false),
    ] {
        let mut session = in_repo("a", "r1");
        session.status = status;
        session.exit_code = exit_code;
        session.is_abandoned = abandoned;
        session.is_inactive = parked;
        for (path, message) in [
            (
                "update",
                DaemonMessage::SessionUpdated {
                    session: session.clone(),
                    request_id: None,
                },
            ),
            (
                "list",
                DaemonMessage::Sessions {
                    sessions: vec![session.clone()],
                },
            ),
        ] {
            let mut model = model_with(vec![in_repo("a", "r1")]);
            flag(&mut model, "a");
            model.apply(&crate::target::HostKey::Local, &message);
            assert_eq!(
                model.local.attention.contains("a"),
                !cleared,
                "{path}: status {status:?}, exit {exit_code:?}, abandoned {abandoned}, parked {parked}"
            );
        }
    }
}

#[test]
fn a_session_list_drops_a_mark_of_an_id_it_no_longer_lists() {
    let mut model = model_with(vec![in_repo("a", "r1"), in_repo("b", "r1")]);
    flag(&mut model, "a");
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("b", "r1")],
        },
    );
    assert!(
        !model.local.attention.contains("a"),
        "the dropped id's mark is gone"
    );
}

fn excluded_in_repo(id: &str) -> SessionSnapshot {
    let mut s = in_repo(id, "r1");
    s.busy_excluded = true;
    s
}

#[test]
fn an_excluded_session_leaf_has_no_attention_highlight() {
    let mut model = model_with(vec![excluded_in_repo("a")]);
    flag(&mut model, "a");
    let leaf = model
        .containers()
        .into_iter()
        .flat_map(|c| c.leaves)
        .find(|l| l.id == "a")
        .expect("a is listed");
    assert!(leaf.busy_excluded, "the leaf carries the flag");
    assert!(leaf.attention, "the raw attention stays for Needs You");
    assert!(!leaf.shows_attention(), "no `!` on an excluded leaf");
}

#[test]
fn an_excluded_leaf_does_not_roll_attention_up_to_its_container() {
    let mut model = model_with(vec![excluded_in_repo("a"), in_repo("b", "r1")]);
    flag(&mut model, "a");
    let rolled = |m: &SidebarModel| m.containers().first().is_some_and(|c| c.attention);
    assert!(!rolled(&model), "the excluded leaf's attention stays put");
    flag(&mut model, "b");
    assert!(rolled(&model), "a counted leaf still rolls up");

    let mut excluded = session("s1");
    excluded.busy_excluded = true;
    let tabs = [tab("t1", &pane("p1", Some("s1")))];
    let attention: HashSet<String> = ["s1".to_owned()].into();
    let tree = build_tab_containers(
        &tabs,
        &[TabHost {
            host: &HostKey::Local,
            sessions: &[excluded],
            runs: &[],
            label_agents: &[],
            rollups: TabRollups {
                session_order: &HashMap::new(),
                attention: &attention,
                unseen: &HashSet::new(),
            },
        }],
        &BTreeSet::new(),
        true,
    );
    assert!(
        tree.iter().all(|c| !c.attention),
        "the tab container skips it too"
    );
}

#[test]
fn leaf_click_clears_attention() {
    let mut model = model_with(vec![in_repo("a", "r1")]);
    flag(&mut model, "a");
    model.clear_attention("a");
    assert!(!attention_of(&model, "a"));
}

fn unseen_of(model: &SidebarModel, id: &str) -> bool {
    model
        .containers()
        .iter()
        .flat_map(|c| c.leaves.iter())
        .find(|l| l.id == id)
        .is_some_and(|l| l.unseen)
}

fn set_status(model: &mut SidebarModel, session: &SessionSnapshot, status: SessionStatus) {
    let mut updated = session.clone();
    updated.status = status;
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionUpdated {
            session: updated,
            request_id: None,
        },
    );
}

/// `session` works, then its turn ends.
fn finish_turn(model: &mut SidebarModel, session: &SessionSnapshot) {
    set_status(model, session, SessionStatus::Working);
    set_status(model, session, SessionStatus::Idle);
}

#[test]
fn background_agent_turn_ending_is_unseen() {
    for mode in [SessionMode::Interactive, SessionMode::Headless] {
        let mut a = in_repo("a", "r1");
        a.mode = mode;
        let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
        model.set_focused_session(Some("b"));
        finish_turn(&mut model, &a);
        assert!(unseen_of(&model, "a"), "{mode:?}");
        assert!(!unseen_of(&model, "b"), "{mode:?}: b never worked");
    }
}

/// `session` goes idle, with `background` work still running or not.
fn set_idle(model: &mut SidebarModel, session: &SessionSnapshot, background: bool) {
    let mut updated = session.clone();
    updated.status = SessionStatus::Idle;
    updated.background = background;
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionUpdated {
            session: updated,
            request_id: None,
        },
    );
}

fn leaf_background(model: &SidebarModel, id: &str) -> Option<bool> {
    model
        .containers()
        .iter()
        .flat_map(|c| c.leaves.iter())
        .find(|l| l.id == id)
        .map(|l| l.background)
}

#[test]
fn a_turn_ending_with_background_is_not_unseen() {
    let a = in_repo("a", "r1");
    let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
    model.set_focused_session(Some("b"));
    set_status(&mut model, &a, SessionStatus::Working);
    set_idle(&mut model, &a, true);
    assert!(!model.is_unseen("a"), "the turn's work is still running");
    assert_eq!(leaf_background(&model, "a"), Some(true));
}

#[test]
fn background_ending_marks_the_session_unseen() {
    let a = in_repo("a", "r1");
    let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
    model.set_focused_session(Some("b"));
    set_status(&mut model, &a, SessionStatus::Working);
    set_idle(&mut model, &a, true);
    set_idle(&mut model, &a, false);
    assert!(model.is_unseen("a"), "the background work ended the turn");
    assert_eq!(leaf_background(&model, "a"), Some(false));

    let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
    model.set_focused_session(Some("a"));
    set_status(&mut model, &a, SessionStatus::Working);
    set_idle(&mut model, &a, true);
    set_idle(&mut model, &a, false);
    assert!(!model.is_unseen("a"), "it ended in the focused pane");
}

#[test]
fn turn_ending_across_a_relist_is_unseen() {
    let a = in_repo("a", "r1");
    let mut model = model_with(vec![a.clone()]);
    set_status(&mut model, &a, SessionStatus::Working);
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![a.clone()],
        },
    );
    assert!(unseen_of(&model, "a"));
}

#[test]
fn shell_turn_is_never_unseen() {
    let sh = shell("s", Some("D:\\r1"), SessionKind::Standalone);
    let mut model = model_with(vec![sh.clone()]);
    finish_turn(&mut model, &sh);
    assert!(!model.is_unseen("s"));
}

#[test]
fn a_turn_ending_after_the_agent_exited_is_not_unseen() {
    let mut a = in_repo("a", "r1");
    a.program_name = Some("nu".to_owned());
    let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
    model.set_focused_session(Some("b"));
    finish_turn(&mut model, &a);
    assert!(!unseen_of(&model, "a"), "its agent had left the shell");
}

#[test]
fn an_agent_exiting_drops_its_unseen_mark() {
    let a = in_repo("a", "r1");
    let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
    model.set_focused_session(Some("b"));
    finish_turn(&mut model, &a);
    assert!(
        unseen_of(&model, "a"),
        "precondition: the turn ended unseen"
    );
    let mut exited = a.clone();
    exited.program_name = Some("nu".to_owned());
    set_status(&mut model, &exited, SessionStatus::Idle);
    assert!(!unseen_of(&model, "a"), "the agent is gone, nothing waits");
}

/// Session `id` of the Claude agent with `program` as the daemon's
/// program name.
fn running(id: &str, program: Option<&str>) -> SessionSnapshot {
    let mut s = session(id);
    s.program_name = program.map(str::to_owned);
    s
}

#[test]
fn an_agent_running_its_tag_is_up_and_not_exited() {
    let agents = [claude_descriptor()];
    let s = running("a", Some(agents[0].tag.as_str()));
    assert!(agent_is_up(&s, &agents));
    assert!(!agent_exited(&s, &agents));
}

#[test]
fn an_agent_whose_shell_runs_again_is_not_up_and_exited() {
    let agents = [claude_descriptor()];
    let s = running("a", Some("nu"));
    assert!(!agent_is_up(&s, &agents));
    assert!(agent_exited(&s, &agents));
}

#[test]
fn an_agent_missing_from_the_list_is_up_and_not_exited() {
    let agents = [test_descriptor()];
    let s = running("a", Some("nu"));
    assert!(agent_is_up(&s, &agents), "nothing says the agent ended");
    assert!(!agent_exited(&s, &agents));
}

#[test]
fn an_agent_with_an_empty_list_is_up_and_not_exited() {
    let s = running("a", Some("nu"));
    assert!(agent_is_up(&s, &[]), "nothing says the agent ended");
    assert!(!agent_exited(&s, &[]));
}

#[test]
fn an_interactive_session_with_no_agent_reads_as_a_shell() {
    let mut s = running("a", Some("nu"));
    s.agent = None;
    for agents in [vec![], vec![claude_descriptor()]] {
        assert!(!agent_is_up(&s, &agents), "no agent to be up");
        assert!(!agent_exited(&s, &agents), "no agent to exit");
    }
}

#[test]
fn the_agent_up_cache_follows_agents_arriving_after_sessions() {
    let host = crate::target::HostKey::Local;
    let shell = running("a", Some("nu"));
    let live = running("b", None);
    let mut model = SidebarModel::new(UiState::default());
    model.apply(
        &host,
        &DaemonMessage::Sessions {
            sessions: vec![shell.clone(), live.clone()],
        },
    );
    for s in [&shell, &live] {
        assert_eq!(
            model.session_agent_up(s),
            agent_is_up(s, &[]),
            "{}: no list yet",
            s.id
        );
    }
    model.set_agents(&host, vec![claude_descriptor()]);
    let agents = [claude_descriptor()];
    for s in [&shell, &live] {
        assert_eq!(
            model.session_agent_up(s),
            agent_is_up(s, &agents),
            "{}: the list arrived",
            s.id
        );
    }
    assert!(!model.session_agent_up(&shell), "the shell runs again");
    assert!(model.session_agent_up(&live), "the agent runs");
}

#[test]
fn a_session_update_refreshes_the_agent_up_cache() {
    let a = running("a", None);
    let mut model = model_with(vec![a.clone()]);
    assert!(model.session_agent_up(&a), "precondition: the agent runs");
    let exited = running("a", Some("nu"));
    set_status(&mut model, &exited, SessionStatus::Idle);
    assert!(!model.session_agent_up(&exited), "the agent ended");
}

#[test]
fn a_removed_session_leaves_the_agent_up_cache() {
    let a = running("a", None);
    let mut model = model_with(vec![a.clone()]);
    assert!(model.local.agent_up.contains("a"), "precondition: cached");
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionRemoved {
            session_id: "a".to_owned(),
        },
    );
    assert!(!model.local.agent_up.contains("a"), "it left the cache");
}

#[test]
fn focused_session_turn_is_seen() {
    let a = in_repo("a", "r1");
    let mut model = model_with(vec![a.clone()]);
    model.set_focused_session(Some("a"));
    finish_turn(&mut model, &a);
    assert!(!model.is_unseen("a"));
}

#[test]
fn unseen_clears_on_any_other_status_seen_or_removal() {
    for clear in [
        "working", "stopped", "asking", "seen", "removed", "relisted",
    ] {
        let a = in_repo("a", "r1");
        let mut model = model_with(vec![a.clone()]);
        finish_turn(&mut model, &a);
        assert!(model.is_unseen("a"), "{clear}: joined first");
        match clear {
            "working" => set_status(&mut model, &a, SessionStatus::Working),
            "stopped" => set_status(&mut model, &a, SessionStatus::Stopped),
            "asking" => set_status(&mut model, &a, SessionStatus::AwaitingInput),
            "seen" => model.mark_seen("a"),
            "removed" => model.apply(
                &crate::target::HostKey::Local,
                &DaemonMessage::SessionRemoved {
                    session_id: "a".to_owned(),
                },
            ),
            _ => model.apply(
                &crate::target::HostKey::Local,
                &DaemonMessage::Sessions {
                    sessions: Vec::new(),
                },
            ),
        }
        assert!(!model.is_unseen("a"), "{clear}");
    }
}

#[test]
fn attention_rolls_up_to_container() {
    let mut model = model_with(vec![in_repo("a", "r1"), in_repo("b", "r1")]);
    let rolled = |m: &SidebarModel| m.containers().first().is_some_and(|c| c.attention);
    assert!(!rolled(&model));
    flag(&mut model, "b");
    assert!(rolled(&model));
}

#[test]
fn session_messages_update_the_session_list() {
    let mut model = model_with(vec![in_repo("a", "r1")]);
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionUpdated {
            session: in_repo("b", "r1"),
            request_id: None,
        },
    );
    assert_eq!(model.local_sessions().len(), 2);
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionRemoved {
            session_id: "a".to_owned(),
        },
    );
    assert_eq!(leaf_ids(&model.containers(), "repo:r1"), ["b"]);
}

#[test]
fn toggling_a_container_collapses_it() {
    let mut model = model_with(vec![in_repo("a", "r1")]);
    model.toggle_container("repo:r1");
    assert!(model.containers().first().is_some_and(|c| c.collapsed));
    assert!(model.ui_state().collapsed_containers.contains("repo:r1"));
    model.toggle_container("repo:r1");
    assert!(model.containers().first().is_some_and(|c| !c.collapsed));
}

#[test]
fn expand_container_opens_a_folded_row_and_leaves_an_open_one_open() {
    let mut model = model_with(vec![in_repo("a", "r1")]);
    model.toggle_container("repo:r1");
    assert!(model.expand_container("repo:r1"), "it was folded");
    assert!(model.containers().first().is_some_and(|c| !c.collapsed));
    assert!(!model.expand_container("repo:r1"), "it was open");
    assert!(model.containers().first().is_some_and(|c| !c.collapsed));
    let host = crate::target::HostKey::Remote("box".to_owned());
    model.toggle_host(&host);
    assert!(model.expand_host(&host));
    assert!(!model.expand_host(&host));
    assert!(
        !model
            .ui_state()
            .collapsed_containers
            .contains(&host_fold_key(&host))
    );
}

#[test]
fn toggling_the_sidebar_flips_collapsed() {
    let mut model = SidebarModel::new(UiState::default());
    model.toggle_sidebar();
    assert!(model.is_collapsed());
    model.toggle_sidebar();
    assert!(!model.is_collapsed());
}

#[test]
fn set_sc_collapsed_returns_whether_the_value_changed() {
    use crate::source_control::{Part, ScKey};
    let mut model = SidebarModel::new(UiState::default());
    let key = ScKey {
        repo_id: "r1".to_owned(),
        worktree: None,
    };
    assert!(model.set_sc_collapsed(&key, Part::Changes, true));
    assert!(
        !model.set_sc_collapsed(&key, Part::Changes, true),
        "the same value again changes nothing"
    );
    assert!(model.set_sc_collapsed(&key, Part::Changes, false));
    assert!(
        !model
            .source_control()
            .is_collapsed(&key, Part::Changes, Some(0)),
        "the stored value beats the collapsed-when-empty default"
    );
}

#[test]
fn width_is_clamped() {
    assert!((clamp_width(100.0, 1000.0) - MIN_WIDTH).abs() < f32::EPSILON);
    assert!((clamp_width(950.0, 1000.0) - 800.0).abs() < f32::EPSILON);
    assert!((clamp_width(300.0, 1000.0) - 300.0).abs() < f32::EPSILON);
    assert!((clamp_width(300.0, 300.0) - MIN_WIDTH).abs() < f32::EPSILON);
    assert!((clamp_width(f32::NAN, 1000.0) - DEFAULT_WIDTH).abs() < f32::EPSILON);
    let mut model = SidebarModel::new(UiState::default());
    model.set_width(5000.0, 1000.0);
    assert!((model.width(1000.0) - 800.0).abs() < f32::EPSILON);
    assert!((model.width(600.0) - 400.0).abs() < f32::EPSILON);
}
