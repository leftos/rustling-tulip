//! The phone's spawn form: the hosts it offers a spawn, where a spawn it
//! sends lands, and its page: Home's New button opens it, every desktop
//! field but Open in draws on it, the pickers push over it and Back or a
//! back gesture steps out of them, then out of the page.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::support;

use daemon_client::device_tokens::DeviceTokenStore as _;
use gpui::{BackGesturePhase, TestAppContext, point, px};
use protocol::{
    AgentDescriptor, AgentId, ChatEntry, ChatOption, ChatPrompt, ChatPromptKind, ChatScreen,
    CheckoutStrategy, ClientMessage, ComposerState, DaemonMessage, EnvName, EnvScope,
    FEATURE_SPAWN_EXTRA_ARGS, MemberSpawnPreview, RootWorktreeStatus, SessionMode, SpawnRequest,
    SpawnTarget, SuggestTarget, WorktreeInfo, WorktreeReusePolicy,
};
use rustling_tulip_native::phone::PhoneRoot;
use rustling_tulip_native::phone::inbox::UI_FOLDER;
use rustling_tulip_native::phone::push::FakePushPlatform;
use rustling_tulip_native::target::{HostKey, Target};
use rustling_tulip_native::{Connection, NetEvent};
use serde_json::json;
use support::{Harness, REMOTE, TestDir, daemon_features, repo, saved_remote, seed_ui, session};

/// The second and third tailnet hosts the picker specs save beside [`REMOTE`].
const OTHER: &str = "den.tail1234.ts.net";
const FAR: &str = "far.tail1234.ts.net";

/// Whether the last frame drew what `selector` tags.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).size.width > px(0.0)
}

/// Types `text` key by key into the focused field.
fn type_text(h: &mut Harness<'_>, text: &str) {
    let keys: Vec<String> = text.chars().map(|c| c.to_string()).collect();
    h.keys(&keys.join(" "));
}

/// Reads the phone's root.
fn phone<R>(h: &mut Harness<'_>, read: impl FnOnce(&PhoneRoot, &gpui::App) -> R) -> R {
    h.cx.update(|window, cx| {
        let phone = window
            .root::<PhoneRoot>()
            .flatten()
            .expect("the window's root is the phone's");
        read(phone.read(cx), cx)
    })
}

/// The text of the phone field tagged `selector`, while it is drawn.
fn field_text(h: &mut Harness<'_>, selector: &str) -> Option<String> {
    phone(h, |phone, cx| phone.field_text(selector, cx))
}

/// The spawn the open form would send.
fn request(h: &mut Harness<'_>) -> SpawnRequest {
    phone(h, |phone, _| phone.spawn_request()).expect("the form is open")
}

/// The branch the spawn the open form would send names.
fn branch(h: &mut Harness<'_>) -> String {
    match request(h).target {
        SpawnTarget::Single { branch_name, .. } => branch_name,
        other => panic!("expected a repo spawn, got {other:?}"),
    }
}

/// A phone, tall enough to show the whole form, with the saved [`REMOTE`]
/// open on `features`, listing `agents` (the registry's when `None`) and
/// repo `r1`; nothing it sent is left unread.
fn phone_listing<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    agents: Option<Vec<AgentDescriptor>>,
    features: Vec<String>,
) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    h.cx.simulate_resize(gpui::size(px(390.0), px(2400.0)));
    let mut host = h.host(&saved_remote());
    host.connect_keeping_sent_with(features);
    if let Some(agents) = agents {
        host.send(DaemonMessage::Agents { agents });
    }
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    host.sent();
    h
}

/// Opens the form with Home's New button; what it sent is drained.
fn open_form(h: &mut Harness<'_>) {
    h.click_on("phone-spawn-open");
    h.host(&saved_remote()).sent();
}

/// A back gesture committed from the spawn page's leading edge.
fn spawn_gesture(h: &mut Harness<'_>) {
    let page = h.bounds("phone-spawn");
    let at = point(page.origin.x + px(4.0), page.origin.y + px(200.0));
    h.back_gesture(BackGesturePhase::Committed, at);
}

/// The remote host's `Branches` reply for `r1`.
fn branches(h: &mut Harness<'_>, local: &[&str], remote: &[&str]) {
    h.host(&saved_remote()).send(DaemonMessage::Branches {
        repo_id: "r1".to_owned(),
        branches: local.iter().map(|b| (*b).to_owned()).collect(),
        current: Some("main".to_owned()),
        remote_branches: remote.iter().map(|b| (*b).to_owned()).collect(),
    });
}

/// The remote host suggests `name` for `r1`, as it answers the form.
fn suggests(h: &mut Harness<'_>, name: &str) {
    h.host(&saved_remote())
        .send(DaemonMessage::BranchNameSuggestion {
            target: SuggestTarget::Repo {
                repo_id: "r1".to_owned(),
            },
            name: name.to_owned(),
            request_id: None,
        });
}

/// The agent whose Main fields are a choice, a toggle and a text field.
fn test_agent() -> AgentDescriptor {
    agent_api::test_agent::DESCRIPTOR.clone()
}

/// Whether `sent` asks for a preview.
fn asks_preview(sent: &[ClientMessage]) -> bool {
    sent.iter()
        .any(|msg| matches!(msg, ClientMessage::PreviewSpawn { .. }))
}

/// A message only a desktop sends: presence, tabs and pane layout.
fn desktop_only(msg: &ClientMessage) -> bool {
    matches!(
        msg,
        ClientMessage::ReportPresence { .. }
            | ClientMessage::CreateTab { .. }
            | ClientMessage::RearrangeTab { .. }
            | ClientMessage::ListTabs
            | ClientMessage::RehostPanes { .. }
            | ClientMessage::RebindHostSessions { .. }
    )
}

/// A phone with the saved [`REMOTE`] open, listing the registry's agents
/// and repo `r1`; nothing it sent is left unread.
fn spawn_phone<'a>(cx: &'a mut gpui::TestAppContext, dir: &TestDir) -> Harness<'a> {
    phone_listing(cx, dir, None, daemon_features())
}

/// A worktree spawn of `r1` on branch `feat`.
fn spawn_request() -> SpawnRequest {
    SpawnRequest {
        label: None,
        target: SpawnTarget::Single {
            repo_id: "r1".to_owned(),
            branch_name: "feat".to_owned(),
            base_branch: None,
            use_worktree: true,
            checkout_strategy: None,
            worktree_reuse: WorktreeReusePolicy::default(),
            existing_worktree: None,
        },
        mode: SessionMode::Interactive,
        initial_prompt: None,
        dangerously_skip_permissions: false,
        agent: None,
        extra_args: Vec::new(),
        extra_env: Vec::new(),
        secret_env_keys: Vec::new(),
        prompt_injector: None,
        request_id: None,
        resume_conversation: None,
    }
}

#[gpui::test]
fn the_phone_offers_no_local_host(cx: &mut gpui::TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);

    let hosts = h.root(|root, _| root.spawn_host_keys());

    assert_eq!(
        hosts,
        vec![HostKey::of(&saved_remote())],
        "only the remote host, never the dormant This PC"
    );
}

#[gpui::test]
fn a_phone_spawn_sends_its_spawn_and_nothing_desktop_only(cx: &mut gpui::TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    let host = HostKey::of(&saved_remote());

    let id = h
        .root_update(|root, _, cx| root.phone_spawn_send(&host, spawn_request(), cx))
        .expect("the host is online");

    let sent = h.host(&saved_remote()).sent();
    assert!(
        sent.iter().any(|msg| matches!(
            msg,
            ClientMessage::SpawnSession(request) if request.request_id.as_deref() == Some(id.as_str())
        )),
        "{sent:?}"
    );
    h.host(&saved_remote()).send(DaemonMessage::SessionUpdated {
        session: session("new").in_repo("r1").build(),
        request_id: Some(id),
    });
    let after = h.host(&saved_remote()).sent();
    assert!(!after.iter().any(desktop_only), "{after:?}");
}

#[gpui::test]
fn a_branches_reply_reaches_the_open_form(cx: &mut gpui::TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    let opened = h.cx.update(|window, cx| {
        let phone = window.root::<PhoneRoot>().flatten().expect("a phone root");
        phone.update(cx, PhoneRoot::open_spawn)
    });
    assert!(opened, "r1 is there to spawn into");
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();

    h.host(&saved_remote()).send(DaemonMessage::Branches {
        repo_id: "r1".to_owned(),
        branches: vec!["main".to_owned(), "dev".to_owned()],
        current: Some("dev".to_owned()),
        remote_branches: Vec::new(),
    });

    let current = h.cx.update(|window, cx| {
        window
            .root::<PhoneRoot>()
            .flatten()
            .and_then(|phone| phone.read(cx).spawn_current_branch())
    });
    assert_eq!(current.as_deref(), Some("dev"));
}

#[gpui::test]
fn new_button_opens_the_form_on_the_first_target(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    assert!(drawn(&mut h, "phone-home"), "Home shows");

    h.click_on("phone-spawn-open");

    assert!(drawn(&mut h, "phone-spawn"), "the spawn page shows");
    assert!(drawn(&mut h, "phone-spawn-title"));
    assert!(!drawn(&mut h, "phone-home"), "the page covers Home");
    let label = phone(&mut h, |phone, _| phone.spawn_target_label()).expect("the form is open");
    assert!(label.contains("r1"), "{label}");
    assert!(
        matches!(&request(&mut h).target, SpawnTarget::Single { repo_id, .. } if repo_id == "r1"),
        "the first repo is the target"
    );
}

#[gpui::test]
fn new_button_hidden_without_an_open_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");

    assert!(
        drawn(&mut h, "phone-settings-open"),
        "the hosts screen's header draws"
    );
    assert!(!drawn(&mut h, "phone-spawn-open"), "no New without a host");
}

#[gpui::test]
fn back_closes_the_form_and_the_gesture_goes_back(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);

    h.click_on("phone-spawn-back");
    assert!(!drawn(&mut h, "phone-spawn"), "Back closes the page");
    assert!(drawn(&mut h, "phone-home"), "Home shows again");

    open_form(&mut h);
    h.click_on("phone-spawn-target");
    assert!(
        drawn(&mut h, "phone-spawn-target-query"),
        "the picker shows"
    );
    spawn_gesture(&mut h);
    assert!(
        drawn(&mut h, "phone-spawn") && !drawn(&mut h, "phone-spawn-target-query"),
        "the gesture pops the picker"
    );
    spawn_gesture(&mut h);
    assert!(!drawn(&mut h, "phone-spawn"), "then closes the page");
    assert!(drawn(&mut h, "phone-home"));
}

#[gpui::test]
fn opening_a_session_closes_the_form(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let platform = Arc::new(FakePushPlatform::default());
    let mut h = Harness::phone_with(cx, &dir, platform.clone());
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    let mut host = h.host(&saved_remote());
    host.connect();
    host.send(DaemonMessage::Sessions {
        sessions: vec![session("s1").in_repo("r1").build()],
    });
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    open_form(&mut h);

    platform.tap(REMOTE, "s1");
    h.cx.run_until_parked_with_frame();

    let shown = phone(&mut h, |phone, _| {
        phone.shown_session().map(|(_, id)| id.to_owned())
    });
    assert_eq!(shown.as_deref(), Some("s1"));
    assert!(!drawn(&mut h, "phone-spawn"), "the page closed for it");
}

#[gpui::test]
fn the_form_opens_on_the_shown_sessions_repo_in_two_panes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    let mut host = h.host(&saved_remote());
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1"), repo("r2", "C:/r2")],
    });
    host.send(DaemonMessage::Sessions {
        sessions: vec![session("s2").in_repo("r2").build()],
    });
    h.cx.simulate_resize(gpui::size(px(1180.0), px(820.0)));
    h.cx.run_until_parked_with_frame();
    let wire = HostKey::of(&saved_remote())
        .wire()
        .expect("a tailnet host has a wire key")
        .to_owned();
    h.click_on(&format!("phone-home-row-{wire}::s2"));
    assert_eq!(
        phone(&mut h, |phone, _| phone
            .shown_session()
            .map(|(_, id)| id.to_owned()))
        .as_deref(),
        Some("s2"),
        "the session shows beside Home"
    );

    open_form(&mut h);

    assert!(
        matches!(&request(&mut h).target, SpawnTarget::Single { repo_id, .. } if repo_id == "r2"),
        "the shown session's repo is the target"
    );
}

#[gpui::test]
fn the_form_lists_every_desktop_field_but_open_in(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = phone_listing(cx, &dir, Some(vec![test_agent()]), daemon_features());
    open_form(&mut h);

    for selector in [
        "phone-spawn-target",
        "phone-spawn-agent-test-agent",
        "phone-spawn-agent-plain-shell",
        "phone-spawn-opt-mode-fast",
        "phone-spawn-opt-sandbox",
        "phone-spawn-opt-0",
        "phone-spawn-worktree",
        "phone-spawn-worktree-mode-new",
        "phone-spawn-branch",
        "phone-spawn-base",
        "phone-spawn-advanced",
        "phone-spawn-submit",
    ] {
        assert!(drawn(&mut h, selector), "{selector} draws");
    }
    for selector in [
        "phone-spawn-placement-current-tab",
        "phone-spawn-placement-new-tab",
    ] {
        assert!(!drawn(&mut h, selector), "{selector} is the desktop's only");
    }
}

#[gpui::test]
fn target_picker_is_a_pushed_page_grouped_by_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [
            { "name": REMOTE, "port": 8787 },
            { "name": OTHER, "port": 8787 },
            { "name": FAR, "port": 8787 },
        ] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.cx.simulate_resize(gpui::size(px(390.0), px(2400.0)));
    let (other, far) = (
        Target::tailnet(OTHER, Some(8787)),
        Target::tailnet(FAR, Some(8787)),
    );
    for name in [REMOTE, OTHER, FAR] {
        h.tokens().set(name, "t1").expect("seed a token");
    }
    let mut box_agent = agent_registry::descriptors()
        .into_iter()
        .next()
        .expect("the registry lists an agent");
    box_agent.id = AgentId("box-agent".to_owned());
    for (target, repo_id) in [
        (saved_remote(), "r1"),
        (other.clone(), "r2"),
        (far.clone(), "r3"),
    ] {
        let mut host = h.host(&target);
        host.connect();
        host.send(DaemonMessage::Repos {
            repos: vec![repo(repo_id, &format!("C:/{repo_id}"))],
        });
    }
    h.host(&other).send(DaemonMessage::Agents {
        agents: vec![box_agent],
    });
    h.host(&far).event(NetEvent::State(Connection::new()));
    open_form(&mut h);
    h.host(&other).sent();

    h.click_on("phone-spawn-target");
    let wire = |target: &Target| HostKey::of(target).wire().unwrap_or_default().to_owned();
    assert!(
        drawn(&mut h, &format!("phone-spawn-group-{}-offline", wire(&far))),
        "the offline host's group is marked"
    );
    assert!(drawn(
        &mut h,
        &format!("phone-spawn-group-{}", wire(&other))
    ));
    h.click_on(&format!("phone-spawn-target-repo-r2@{}", wire(&other)));

    assert!(
        !drawn(&mut h, "phone-spawn-target-query"),
        "the pick returns to the form"
    );
    let sent = h.host(&other).sent();
    assert!(
        sent.iter()
            .any(|msg| matches!(msg, ClientMessage::ListBranches { .. })),
        "the new host is asked for its branches: {sent:?}"
    );
    assert_eq!(
        request(&mut h).agent.map(|agent| agent.agent.0),
        Some("box-agent".to_owned()),
        "that host's agents"
    );
}

#[gpui::test]
fn existing_worktree_picker_pins_the_choice(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    h.click_on("phone-spawn-worktree-mode-existing");
    h.host(&saved_remote()).send(DaemonMessage::Worktrees {
        repo_id: "r1".to_owned(),
        worktrees: vec![WorktreeInfo {
            branch: "feat".to_owned(),
            path: "C:/wt/x".to_owned(),
            status: RootWorktreeStatus::Detached,
            group_path: None,
            size_bytes: None,
            last_modified_unix: None,
        }],
    });

    h.click_on("phone-spawn-existing");
    h.click_on("phone-spawn-existing-C:/wt/x");

    assert!(drawn(&mut h, "phone-spawn-existing"), "back on the form");
    assert!(
        matches!(
            request(&mut h).target,
            SpawnTarget::Single {
                existing_worktree: Some(_),
                ..
            }
        ),
        "the spawn is pinned to the worktree"
    );
}

#[gpui::test]
fn branch_picker_pick_and_random(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    branches(&mut h, &["main", "dev"], &[]);

    h.click_on("phone-spawn-branch");
    assert!(drawn(&mut h, "phone-spawn-branch-input"));
    assert!(drawn(&mut h, "phone-spawn-branch-row-0"));
    h.click_on("phone-spawn-branch-row-1");

    assert!(!drawn(&mut h, "phone-spawn-branch-input"), "the pick pops");
    let picked = branch(&mut h);
    assert!(["main", "dev"].contains(&picked.as_str()), "{picked}");

    h.click_on("phone-spawn-branch");
    h.click_on("phone-spawn-branch-random");
    let sent = h.host(&saved_remote()).sent();
    assert!(
        sent.iter()
            .any(|msg| matches!(msg, ClientMessage::SuggestBranchName { .. })),
        "Random asks the host for a name: {sent:?}"
    );
}

#[gpui::test]
fn base_picker_lists_remote_refs(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    branches(&mut h, &["main"], &["origin/main", "origin/dev"]);

    h.click_on("phone-spawn-base");
    assert!(drawn(&mut h, "phone-spawn-base-input"));
    assert!(drawn(&mut h, "phone-spawn-base-row-1"));
    h.click_on("phone-spawn-base-row-0");

    let base = match request(&mut h).target {
        SpawnTarget::Single { base_branch, .. } => base_branch,
        other => panic!("expected a repo spawn, got {other:?}"),
    };
    assert!(
        base.as_deref()
            .is_some_and(|base| base.starts_with("origin/")),
        "{base:?}"
    );
}

#[gpui::test]
fn preview_shows_collision_and_reuse_choice(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    suggests(&mut h, "feat");
    h.advance(Duration::from_millis(260));
    h.host(&saved_remote()).sent();

    h.host(&saved_remote()).send(DaemonMessage::SpawnPreview {
        repo_id: "r1".to_owned(),
        branch_name: "feat".to_owned(),
        preview: MemberSpawnPreview {
            repo_id: "r1".to_owned(),
            repo_name: "R1".to_owned(),
            branch_exists: false,
            effective_base: Some("main".to_owned()),
            worktree_path: "C:/wt/r1".to_owned(),
            resolved_base_ref: Some("origin/main".to_owned()),
            base_remote_ref: Some("origin/main".to_owned()),
            base_behind_remote: None,
            worktree_exists: true,
            existing_worktree_head: Some("abc1234".to_owned()),
            existing_worktree_dirty: false,
            existing_worktree_behind_base: None,
            existing_branch_head: None,
            existing_branch_behind_base: None,
        },
        request_id: None,
    });

    assert!(
        drawn(&mut h, "phone-spawn-collision"),
        "the collision shows"
    );
    assert!(drawn(&mut h, "phone-spawn-collision-reuse"));
    h.click_on("phone-spawn-collision-recreate");
    assert!(
        matches!(
            request(&mut h).target,
            SpawnTarget::Single {
                worktree_reuse: WorktreeReusePolicy::RecreateFromBase,
                ..
            }
        ),
        "Recreate reaches the spawn"
    );
}

#[gpui::test]
fn typing_a_branch_updates_the_request(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    h.click_on("phone-spawn-branch");
    h.click_on("phone-spawn-branch-input");

    type_text(&mut h, "feat");

    assert_eq!(
        field_text(&mut h, "phone-spawn-branch-input").as_deref(),
        Some("feat")
    );
    assert_eq!(branch(&mut h), "feat");
}

#[gpui::test]
fn the_suggested_branch_fills_the_branch_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);

    suggests(&mut h, "wt/brave-fox");

    assert_eq!(branch(&mut h), "wt/brave-fox");
}

#[gpui::test]
fn the_preview_waits_250_ms(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    suggests(&mut h, "feat");
    h.host(&saved_remote()).sent();

    h.advance(Duration::from_millis(100));
    assert!(
        !asks_preview(&h.host(&saved_remote()).sent()),
        "not before the debounce"
    );
    h.advance(Duration::from_millis(200));
    assert!(
        asks_preview(&h.host(&saved_remote()).sent()),
        "once the debounce runs out"
    );
}

#[gpui::test]
fn advanced_is_closed_until_toggled(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    assert!(!drawn(&mut h, "phone-spawn-env-add"));

    h.click_on("phone-spawn-advanced");

    assert!(drawn(&mut h, "phone-spawn-env-add"));
    assert!(drawn(&mut h, "phone-spawn-args"));
}

#[gpui::test]
fn env_rows_add_edit_remove_and_reach_the_request(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    h.click_on("phone-spawn-advanced");
    h.click_on("phone-spawn-env-add");

    h.click_on("phone-spawn-env-0-key");
    type_text(&mut h, "FOO");
    h.click_on("phone-spawn-env-0-value");
    type_text(&mut h, "bar");
    assert_eq!(
        request(&mut h).extra_env,
        vec![("FOO".to_owned(), "bar".to_owned())]
    );

    h.click_on("phone-spawn-env-remove-0");
    assert!(request(&mut h).extra_env.is_empty(), "the row is gone");
    assert!(!drawn(&mut h, "phone-spawn-env-0-key"));
}

#[gpui::test]
fn a_secret_row_masks_its_value_and_reveal_toggles(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    h.click_on("phone-spawn-advanced");
    h.click_on("phone-spawn-env-add");
    h.click_on("phone-spawn-env-0-key");
    type_text(&mut h, "MY_VAR");
    h.click_on("phone-spawn-env-0-value");
    type_text(&mut h, "x");
    assert!(
        !drawn(&mut h, "phone-spawn-env-value-0-reveal"),
        "not a secret yet"
    );

    h.click_on("phone-spawn-env-secret-0");

    assert!(
        phone(&mut h, |phone, _| phone.spawn_env_masked(0)),
        "a secret's value is masked"
    );
    assert_eq!(request(&mut h).secret_env_keys, vec!["MY_VAR".to_owned()]);
    h.click_on("phone-spawn-env-value-0-reveal");
    assert!(
        !phone(&mut h, |phone, _| phone.spawn_env_masked(0)),
        "Show reveals it"
    );
}

#[gpui::test]
fn extra_args_hidden_without_the_feature(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let features = daemon_features()
        .into_iter()
        .filter(|feature| feature != FEATURE_SPAWN_EXTRA_ARGS)
        .collect();
    let mut h = phone_listing(cx, &dir, None, features);
    open_form(&mut h);
    h.click_on("phone-spawn-advanced");

    h.click_on("phone-spawn-args");
    type_text(&mut h, "--x");

    assert_eq!(
        field_text(&mut h, "phone-spawn-args").as_deref(),
        Some(""),
        "the field takes no typing"
    );
    assert_eq!(request(&mut h).extra_args, Vec::<String>::new());
}

#[gpui::test]
fn an_agents_advanced_fields_draw_under_the_toggle(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    assert!(!drawn(&mut h, "phone-spawn-opt-permission-mode-plan"));

    h.click_on("phone-spawn-advanced");

    assert!(drawn(&mut h, "phone-spawn-opt-permission-mode-plan"));
    assert!(drawn(&mut h, "phone-spawn-opt-model-sonnet"));
    let toggle = h.bounds("phone-spawn-advanced").top();
    assert!(toggle < h.bounds("phone-spawn-opt-permission-mode-plan").top());
}

#[gpui::test]
fn picking_a_model_sets_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    h.click_on("phone-spawn-advanced");
    assert!(drawn(&mut h, "phone-spawn-opt-model-sonnet"));

    h.click_on("phone-spawn-opt-model-sonnet");

    assert_eq!(
        phone(&mut h, |phone, _| {
            phone
                .spawn_request()
                .and_then(|request| request.agent)
                .and_then(|agent| agent.options.get("model").cloned())
        }),
        Some(protocol::OptionValue::Text("sonnet".to_owned())),
        "the click picks sonnet"
    );
}

/// The saved host's wire key, as Home's row selectors carry it.
fn wire() -> String {
    HostKey::of(&saved_remote())
        .wire()
        .expect("a tailnet host has a wire key")
        .to_owned()
}

/// The request id of the one `ListEnvNames` in `sent`.
fn env_names_request(sent: &[ClientMessage]) -> Option<String> {
    sent.iter()
        .find_map(|msg| match msg {
            ClientMessage::ListEnvNames { request_id } => Some(request_id.clone()),
            _ => None,
        })
        .flatten()
}

#[gpui::test]
fn an_env_name_list_opens_on_dollar_and_closes_on_pick_or_clear(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    h.click_on("phone-spawn-open");
    let sent = h.host(&saved_remote()).sent();
    h.host(&saved_remote()).send(DaemonMessage::EnvNames {
        names: vec![EnvName {
            name: "FOO_HOME".to_owned(),
            scopes: vec![EnvScope::User],
        }],
        request_id: env_names_request(&sent),
    });
    h.click_on("phone-spawn-advanced");
    h.click_on("phone-spawn-env-add");
    h.click_on("phone-spawn-env-0-value");
    assert!(
        !drawn(&mut h, "phone-spawn-env-0-name-0"),
        "closed until `$`"
    );

    type_text(&mut h, "$");
    assert!(
        drawn(&mut h, "phone-spawn-env-0-name-0"),
        "`$` opens the names"
    );
    h.click_on("phone-spawn-env-0-name-0");
    assert!(
        !drawn(&mut h, "phone-spawn-env-0-name-0"),
        "a pick closes them"
    );
    let value = field_text(&mut h, "phone-spawn-env-0-value").unwrap_or_default();
    assert!(value.contains("FOO_HOME"), "{value}");

    h.click_on("phone-spawn-env-0-value");
    for _ in 0..value.chars().count() {
        h.keys("backspace");
    }
    assert_eq!(
        field_text(&mut h, "phone-spawn-env-0-value").as_deref(),
        Some("")
    );
    assert!(
        !drawn(&mut h, "phone-spawn-env-0-name-0"),
        "a cleared value lists nothing"
    );

    type_text(&mut h, "$");
    assert!(
        drawn(&mut h, "phone-spawn-env-0-name-0"),
        "`$` opens them again"
    );
    h.click_on("phone-spawn-env-0-key");
    type_text(&mut h, "K");
    assert!(
        !drawn(&mut h, "phone-spawn-env-0-name-0"),
        "typing in another field closes them"
    );
}

#[gpui::test]
fn the_no_repos_page_becomes_the_form_when_a_repo_arrives(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    h.host(&saved_remote()).connect();

    h.click_on("phone-spawn-open");
    assert!(drawn(&mut h, "phone-spawn"), "the page shows");
    assert!(!drawn(&mut h, "phone-spawn-target"), "with no form yet");

    h.host(&saved_remote()).send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });

    assert!(
        drawn(&mut h, "phone-spawn-target"),
        "the form opens in place"
    );
    assert!(
        matches!(&request(&mut h).target, SpawnTarget::Single { repo_id, .. } if repo_id == "r1")
    );
}

#[gpui::test]
fn no_prompt_sheet_over_the_spawn_page(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    h.host(&saved_remote()).send(DaemonMessage::Sessions {
        sessions: vec![session("a").in_repo("r1").status("working").build()],
    });
    h.cx.simulate_resize(gpui::size(px(1180.0), px(820.0)));
    h.cx.run_until_parked_with_frame();
    h.click_on(&format!("phone-home-row-{}::a", wire()));
    let request = h
        .host(&saved_remote())
        .sent()
        .into_iter()
        .find_map(|msg| match msg {
            ClientMessage::LoadChat {
                session_id,
                request_id,
            } if session_id == "a" => Some(request_id),
            _ => None,
        })
        .expect("selecting the session loads its chat");
    let question = ChatPrompt {
        id: "q1".to_owned(),
        kind: ChatPromptKind::Question,
        subject: "calc.py".to_owned(),
        body: "Which operator?".to_owned(),
        options: [(1, "sub"), (2, "div")]
            .into_iter()
            .map(|(number, label)| ChatOption {
                number,
                label: label.to_owned(),
                description: None,
                selected: false,
            })
            .collect(),
        questions: Vec::new(),
        can_amend: true,
        always_allow_tip: None,
        multi: false,
        cursor: None,
        adjust: None,
        preview: None,
    };
    let mut host = h.host(&saved_remote());
    host.send(DaemonMessage::Chat {
        session_id: "a".to_owned(),
        entries: vec![ChatEntry::User {
            id: "u1".to_owned(),
            text: "message u1".to_owned(),
            pending: false,
        }],
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Ready,
            prompt: None,
        },
        request_id: request,
        catching_up: false,
    });
    host.send(DaemonMessage::ChatScreenChanged {
        session_id: "a".to_owned(),
        screen: ChatScreen {
            composer: ComposerState::Dialog,
            prompt: Some(question),
        },
    });
    h.cx.run_until_parked_with_frame();
    assert!(drawn(&mut h, "phone-prompt-sheet"), "the question is up");

    h.click_on("phone-spawn-open");

    assert!(drawn(&mut h, "phone-spawn"));
    assert!(
        !drawn(&mut h, "phone-prompt-sheet"),
        "the question waits under the page"
    );
}

#[gpui::test]
fn a_share_waits_under_the_spawn_page(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    h.host(&saved_remote()).send(DaemonMessage::Sessions {
        sessions: vec![session("a").in_repo("r1").status("working").build()],
    });
    open_form(&mut h);
    let inbox = dir.path().join(UI_FOLDER);
    std::fs::create_dir_all(&inbox).expect("make the share inbox");
    let created = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after the epoch")
        .as_millis();
    let manifest = json!({ "v": 1, "id": "t1", "kind": "text", "text": "hi", "created": created });
    std::fs::write(inbox.join("t1.json"), manifest.to_string()).expect("write the manifest");
    let foreground = |h: &mut Harness<'_>| {
        h.cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
        h.cx.run_until_parked_with_frame();
        h.cx.simulate_visibility_change(gpui::WindowVisibility::Visible);
        h.cx.run_until_parked_with_frame();
    };

    foreground(&mut h);
    assert_eq!(
        phone(&mut h, |phone, _| phone.share_sheet_rows()),
        None,
        "no share sheet over the page"
    );

    h.click_on("phone-spawn-back");
    foreground(&mut h);
    assert!(
        phone(&mut h, |phone, _| phone.share_sheet_rows()).is_some(),
        "the share asks once the page is gone"
    );
}

#[gpui::test]
fn the_current_branch_row_is_tagged(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    branches(&mut h, &["main", "dev"], &[]);

    h.click_on("phone-spawn-branch");

    assert!(
        drawn(&mut h, "phone-spawn-branch-row-0-current"),
        "main is checked out"
    );
    assert!(!drawn(&mut h, "phone-spawn-branch-row-1-current"));
}

#[gpui::test]
fn the_existing_picker_says_loading_before_the_worktrees(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    h.click_on("phone-spawn-worktree-mode-existing");

    h.click_on("phone-spawn-existing");
    assert!(
        drawn(&mut h, "phone-spawn-existing-placeholder"),
        "Loading… while nothing is listed"
    );

    h.host(&saved_remote()).send(DaemonMessage::Worktrees {
        repo_id: "r1".to_owned(),
        worktrees: vec![WorktreeInfo {
            branch: "feat".to_owned(),
            path: "C:/wt/x".to_owned(),
            status: RootWorktreeStatus::Detached,
            group_path: None,
            size_bytes: None,
            last_modified_unix: None,
        }],
    });
    assert!(!drawn(&mut h, "phone-spawn-existing-placeholder"));
    assert!(drawn(&mut h, "phone-spawn-existing-C:/wt/x"));
}

/// The spawns among `sent`.
fn spawn_requests(sent: &[ClientMessage]) -> Vec<SpawnRequest> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::SpawnSession(request) => Some(request.clone()),
            _ => None,
        })
        .collect()
}

/// The one spawn among `sent`, and its request id.
fn the_spawn(sent: &[ClientMessage]) -> (SpawnRequest, String) {
    let spawns = spawn_requests(sent);
    let [request] = spawns.as_slice() else {
        panic!("expected one spawn, got {sent:?}");
    };
    let id = request
        .request_id
        .clone()
        .expect("a spawn carries a request id");
    (request.clone(), id)
}

/// The id of the session the phone shows, if any.
fn shown(h: &mut Harness<'_>) -> Option<String> {
    phone(h, |phone, _| {
        phone.shown_session().map(|(_, id)| id.to_owned())
    })
}

/// The spawn page's error line, while it says something.
fn error_line(h: &mut Harness<'_>) -> Option<String> {
    phone(h, |phone, _| phone.spawn_error())
}

/// `target`'s connection dropped.
fn drop_connection(h: &mut Harness<'_>, target: &Target) {
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    conn.on_socket_open(8787);
    let _ = conn.on_closed("dropped".to_owned());
    h.host(target).event(NetEvent::State(conn));
    h.cx.run_until_parked_with_frame();
}

/// The form open on `r1` with branch `feat` suggested, ready to send.
fn ready_form(h: &mut Harness<'_>) {
    open_form(h);
    suggests(h, "feat");
    h.host(&saved_remote()).sent();
}

/// The form open on `r1` spawning in place, `feat` typed in its branch
/// field; what it sent is drained.
fn in_place_form(h: &mut Harness<'_>) {
    open_form(h);
    h.click_on("phone-spawn-worktree");
    h.click_on("phone-spawn-branch");
    h.click_on("phone-spawn-branch-input");
    type_text(h, "feat");
    h.click_on("phone-spawn-back");
    assert!(drawn(h, "phone-spawn-submit"), "back on the form");
    h.host(&saved_remote()).sent();
}

/// The session the host's echo of spawn `id` reports.
fn landed(h: &mut Harness<'_>, session_id: &str, id: &str) {
    h.host(&saved_remote()).send(DaemonMessage::SessionUpdated {
        session: session(session_id).in_repo("r1").build(),
        request_id: Some(id.to_owned()),
    });
    h.cx.run_until_parked_with_frame();
}

/// The host asks before switching `r1`'s dirty tree to the branch
/// `request` spawns in place.
fn asks_checkout(h: &mut Harness<'_>, request: &SpawnRequest) {
    let SpawnTarget::Single { branch_name, .. } = &request.target else {
        panic!("expected a repo spawn, got {request:?}");
    };
    h.host(&saved_remote())
        .send(DaemonMessage::CheckoutConfirmRequired {
            repo_id: "r1".to_owned(),
            branch: branch_name.clone(),
            dirty_count: 3,
            request_id: request.request_id.clone(),
        });
    h.cx.run_until_parked_with_frame();
}

#[gpui::test]
fn submit_sends_the_form_to_its_host_and_opens_the_new_session(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = phone_listing(cx, &dir, Some(vec![test_agent()]), daemon_features());
    ready_form(&mut h);

    h.click_on("phone-spawn-submit");

    let sent = h.host(&saved_remote()).sent();
    assert!(
        !sent.iter().any(desktop_only),
        "nothing desktop-only: {sent:?}"
    );
    let (request, id) = the_spawn(&sent);
    assert!(
        matches!(&request.target, SpawnTarget::Single { repo_id, branch_name, .. }
            if repo_id == "r1" && branch_name == "feat"),
        "{request:?}"
    );
    assert_eq!(
        request.agent.map(|agent| agent.agent),
        Some(test_agent().id),
        "the chosen agent"
    );
    assert!(
        drawn(&mut h, "phone-spawn-sending"),
        "the spawn is on its way"
    );

    landed(&mut h, "n1", &id);

    assert_eq!(
        shown(&mut h).as_deref(),
        Some("n1"),
        "the new session opens"
    );
    assert!(!drawn(&mut h, "phone-spawn"), "the page closed for it");
    let after = h.host(&saved_remote()).sent();
    assert!(!after.iter().any(desktop_only), "{after:?}");
}

#[gpui::test]
fn submit_to_another_host_goes_to_that_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [
            { "name": REMOTE, "port": 8787 },
            { "name": OTHER, "port": 8787 },
        ] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.cx.simulate_resize(gpui::size(px(390.0), px(2400.0)));
    for name in [REMOTE, OTHER] {
        h.tokens().set(name, "t1").expect("seed a token");
    }
    let other = Target::tailnet(OTHER, Some(8787));
    for (target, repo_id) in [(saved_remote(), "r1"), (other.clone(), "r2")] {
        let mut host = h.host(&target);
        host.connect();
        host.send(DaemonMessage::Repos {
            repos: vec![repo(repo_id, &format!("C:/{repo_id}"))],
        });
    }
    open_form(&mut h);
    h.click_on("phone-spawn-target");
    let wire = HostKey::of(&other).wire().unwrap_or_default().to_owned();
    h.click_on(&format!("phone-spawn-target-repo-r2@{wire}"));
    h.host(&other).send(DaemonMessage::BranchNameSuggestion {
        target: SuggestTarget::Repo {
            repo_id: "r2".to_owned(),
        },
        name: "feat".to_owned(),
        request_id: None,
    });
    h.host(&saved_remote()).sent();
    h.host(&other).sent();

    h.click_on("phone-spawn-submit");

    assert!(
        spawn_requests(&h.host(&saved_remote()).sent()).is_empty(),
        "nothing goes to the first host"
    );
    let (request, id) = the_spawn(&h.host(&other).sent());
    assert!(matches!(&request.target, SpawnTarget::Single { repo_id, .. } if repo_id == "r2"));
    h.host(&other).send(DaemonMessage::SessionUpdated {
        session: session("n2").in_repo("r2").build(),
        request_id: Some(id),
    });
    h.cx.run_until_parked_with_frame();
    let opened = phone(&mut h, |phone, _| {
        phone
            .shown_session()
            .map(|(host, id)| (host.clone(), id.to_owned()))
    });
    assert_eq!(opened, Some((HostKey::of(&other), "n2".to_owned())));
}

#[gpui::test]
fn a_refused_spawn_shows_the_text_and_can_be_retried(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    ready_form(&mut h);
    h.click_on("phone-spawn-submit");
    let (_, id) = the_spawn(&h.host(&saved_remote()).sent());

    h.host(&saved_remote()).send(DaemonMessage::ActionFailed {
        title: "Couldn't spawn".to_owned(),
        detail: "feat is checked out in another worktree".to_owned(),
        hint: None,
        request_id: Some(id),
    });
    h.cx.run_until_parked_with_frame();

    assert!(drawn(&mut h, "phone-spawn-error"), "the refusal shows");
    assert_eq!(
        error_line(&mut h).as_deref(),
        Some("feat is checked out in another worktree")
    );
    assert!(!drawn(&mut h, "phone-spawn-sending"));
    assert!(
        h.root(|root, _| root.action_failed().is_none()),
        "the phone said it, so the root's notice is gone"
    );
    h.click_on("phone-spawn-submit");
    assert_eq!(
        spawn_requests(&h.host(&saved_remote()).sent()).len(),
        1,
        "Spawn sends again"
    );
}

#[gpui::test]
fn an_offline_host_is_not_submittable(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    ready_form(&mut h);
    drop_connection(&mut h, &saved_remote());

    h.click_on("phone-spawn-submit");

    assert_eq!(spawn_requests(&h.host(&saved_remote()).sent()), Vec::new());
    let line = error_line(&mut h).expect("the page says why");
    assert!(
        line.ends_with(" is offline. Spawn again once it reconnects."),
        "{line}"
    );
    assert!(
        !drawn(&mut h, "phone-spawn-sending"),
        "nothing is on its way"
    );
}

#[gpui::test]
fn a_host_dropping_mid_spawn_says_so(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    ready_form(&mut h);
    h.click_on("phone-spawn-submit");
    let (_, id) = the_spawn(&h.host(&saved_remote()).sent());

    drop_connection(&mut h, &saved_remote());

    assert_eq!(
        error_line(&mut h).as_deref(),
        Some("The host disconnected before it answered. The session may still appear on Home.")
    );
    assert!(!drawn(&mut h, "phone-spawn-sending"));
    landed(&mut h, "n1", &id);
    assert_eq!(shown(&mut h), None, "a late echo opens nothing");
}

#[gpui::test]
fn back_while_spawning_keeps_the_spawn_but_does_not_open_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    ready_form(&mut h);
    h.click_on("phone-spawn-submit");
    let (_, id) = the_spawn(&h.host(&saved_remote()).sent());

    h.click_on("phone-spawn-back");
    assert!(!drawn(&mut h, "phone-spawn"), "Back closes the page");
    landed(&mut h, "n1", &id);

    assert_eq!(shown(&mut h), None, "the spawn lands without opening");
    assert!(drawn(&mut h, "phone-home"), "Home stays");
}

#[gpui::test]
fn the_worktree_default_change_is_sent_with_the_spawn(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    in_place_form(&mut h);

    h.click_on("phone-spawn-submit");

    let sent = h.host(&saved_remote()).sent();
    let change = sent
        .iter()
        .position(|msg| {
            matches!(msg, ClientMessage::SetRepoWorktreeDefault { repo_id, value: false }
                if repo_id == "r1")
        })
        .expect("the worktree default goes with the spawn");
    let spawn = sent
        .iter()
        .position(|msg| matches!(msg, ClientMessage::SpawnSession(_)))
        .expect("the spawn goes");
    assert!(change < spawn, "the default first: {sent:?}");
}

#[gpui::test]
fn an_in_place_spawn_asks_before_switching_a_dirty_tree(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    in_place_form(&mut h);
    h.click_on("phone-spawn-submit");
    let (request, _) = the_spawn(&h.host(&saved_remote()).sent());

    asks_checkout(&mut h, &request);
    assert!(drawn(&mut h, "phone-spawn-checkout"), "the phone asks");
    assert_eq!(
        h.root(|root, _| root.checkout_title()).as_deref(),
        Some("Switch branch in place?")
    );
    for selector in [
        "phone-spawn-checkout-title",
        "phone-spawn-checkout-body",
        "phone-spawn-checkout-cancel",
        "phone-spawn-checkout-stash",
        "phone-spawn-checkout-carry",
    ] {
        assert!(drawn(&mut h, selector), "{selector} draws");
    }
    h.click_on("phone-spawn-checkout-cancel");
    assert!(!drawn(&mut h, "phone-spawn-checkout"), "Cancel ends it");
    assert!(drawn(&mut h, "phone-spawn"), "and the form stays");
    assert_eq!(spawn_requests(&h.host(&saved_remote()).sent()), Vec::new());

    h.click_on("phone-spawn-submit");
    let (request, id) = the_spawn(&h.host(&saved_remote()).sent());
    asks_checkout(&mut h, &request);
    h.click_on("phone-spawn-checkout-stash");
    let (retry, retry_id) = the_spawn(&h.host(&saved_remote()).sent());
    assert_eq!(retry_id, id, "resent under the same id");
    assert!(matches!(
        retry.target,
        SpawnTarget::Single {
            checkout_strategy: Some(CheckoutStrategy::Stash),
            ..
        }
    ));
    assert!(!drawn(&mut h, "phone-spawn-checkout"));
    landed(&mut h, "n1", &id);
    assert_eq!(shown(&mut h).as_deref(), Some("n1"), "then it lands");
}

#[gpui::test]
fn an_open_session_cancels_this_pages_checkout_prompt(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let platform = Arc::new(FakePushPlatform::default());
    let mut h = Harness::phone_with(cx, &dir, platform.clone());
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    h.cx.simulate_resize(gpui::size(px(390.0), px(2400.0)));
    let mut host = h.host(&saved_remote());
    host.connect();
    host.send(DaemonMessage::Sessions {
        sessions: vec![session("s1").in_repo("r1").build()],
    });
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    in_place_form(&mut h);
    h.click_on("phone-spawn-submit");
    let (request, _) = the_spawn(&h.host(&saved_remote()).sent());
    asks_checkout(&mut h, &request);
    assert!(drawn(&mut h, "phone-spawn-checkout"));

    platform.tap(REMOTE, "s1");
    h.cx.run_until_parked_with_frame();

    assert_eq!(shown(&mut h).as_deref(), Some("s1"));
    assert!(!drawn(&mut h, "phone-spawn"), "the page closed");
    assert!(
        h.root(|root, _| root.checkout_prompt().is_none()),
        "its prompt was answered Cancel"
    );
    assert!(
        spawn_requests(&h.host(&saved_remote()).sent()).is_empty(),
        "nothing resent"
    );
}

#[gpui::test]
fn the_share_confirm_guards_an_active_worktree(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    open_form(&mut h);
    h.click_on("phone-spawn-worktree-mode-existing");
    h.host(&saved_remote()).send(DaemonMessage::Worktrees {
        repo_id: "r1".to_owned(),
        worktrees: vec![WorktreeInfo {
            branch: "feat".to_owned(),
            path: "C:/wt/x".to_owned(),
            status: RootWorktreeStatus::Active,
            group_path: None,
            size_bytes: None,
            last_modified_unix: None,
        }],
    });
    h.click_on("phone-spawn-existing");
    h.click_on("phone-spawn-existing-C:/wt/x");
    h.host(&saved_remote()).sent();

    h.click_on("phone-spawn-submit");
    assert!(drawn(&mut h, "phone-spawn-share"), "the confirm asks");
    assert_eq!(spawn_requests(&h.host(&saved_remote()).sent()), Vec::new());
    h.click_on("phone-spawn-share-worktree-cancel");
    assert!(!drawn(&mut h, "phone-spawn-share"));
    assert!(
        spawn_requests(&h.host(&saved_remote()).sent()).is_empty(),
        "Cancel sends nothing"
    );

    h.click_on("phone-spawn-submit");
    h.click_on("phone-spawn-share-worktree-ok");
    let (request, _) = the_spawn(&h.host(&saved_remote()).sent());
    assert!(matches!(
        request.target,
        SpawnTarget::Single { ref existing_worktree, .. }
            if existing_worktree.as_deref() == Some("C:/wt/x")
    ));
}

#[gpui::test]
fn no_linear_card_over_the_spawn_page(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    let mut host = h.host(&saved_remote());
    host.connect_with_features(&[protocol::FEATURE_LINEAR_LINKS]);
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    host.send(DaemonMessage::Sessions {
        sessions: vec![
            session("n")
                .label("RT-12 Fix the login loop")
                .in_repo("r1")
                .status("working")
                .build(),
        ],
    });
    host.send(DaemonMessage::LinearContext {
        team_keys: vec!["RT".to_owned()],
        workspace: Some("acme".to_owned()),
        key_configured: true,
    });
    h.cx.simulate_resize(gpui::size(px(1180.0), px(820.0)));
    h.cx.run_until_parked_with_frame();
    h.tap_on("phone-home-row-chip-n");
    assert!(
        drawn(&mut h, "phone-linear-sheet"),
        "the card is up over Home"
    );

    let opened = h.cx.update(|window, cx| {
        let phone = window.root::<PhoneRoot>().flatten().expect("a phone root");
        phone.update(cx, PhoneRoot::open_spawn)
    });
    h.cx.run_until_parked_with_frame();

    assert!(opened && drawn(&mut h, "phone-spawn"), "the page shows");
    assert!(
        !drawn(&mut h, "phone-linear-sheet"),
        "the card waits under the page"
    );
}

/// Whether the root still shows spawn `id`'s "Spawning session…" toast,
/// which ends with the spawn.
fn spawning_toast(h: &mut Harness<'_>, id: &str) -> bool {
    h.root(|root, _| {
        root.toasts()
            .iter()
            .any(|toast| toast.key.as_deref().is_some_and(|key| key.contains(id)))
    })
}

#[gpui::test]
fn a_late_checkout_prompt_after_back_is_cancelled_and_the_next_spawn_asks(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    in_place_form(&mut h);
    h.click_on("phone-spawn-submit");
    let (first, first_id) = the_spawn(&h.host(&saved_remote()).sent());
    assert!(spawning_toast(&mut h, &first_id), "the spawn is pending");
    h.click_on("phone-spawn-back");

    asks_checkout(&mut h, &first);

    assert!(
        h.root(|root, _| root.checkout_prompt().is_none()),
        "the prompt no page draws is answered"
    );
    assert!(
        !spawning_toast(&mut h, &first_id),
        "Cancel ended the root's pending spawn"
    );
    assert_eq!(spawn_requests(&h.host(&saved_remote()).sent()), Vec::new());

    in_place_form(&mut h);
    h.click_on("phone-spawn-submit");
    let (second, _) = the_spawn(&h.host(&saved_remote()).sent());
    asks_checkout(&mut h, &second);
    assert!(
        drawn(&mut h, "phone-spawn-checkout"),
        "the next spawn's prompt shows"
    );
}

#[gpui::test]
fn a_registry_close_cancels_the_shown_checkout_prompt(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    in_place_form(&mut h);
    h.click_on("phone-spawn-submit");
    let (request, id) = the_spawn(&h.host(&saved_remote()).sent());
    asks_checkout(&mut h, &request);
    assert!(drawn(&mut h, "phone-spawn-checkout"));

    h.host(&saved_remote())
        .send(DaemonMessage::Repos { repos: Vec::new() });
    h.cx.run_until_parked_with_frame();

    assert!(
        !drawn(&mut h, "phone-spawn"),
        "nothing is left to spawn into"
    );
    assert!(
        h.root(|root, _| root.checkout_prompt().is_none()),
        "the page's prompt went with it"
    );
    assert!(!spawning_toast(&mut h, &id), "answered Cancel");
}

#[gpui::test]
fn a_second_tap_on_the_checkout_answers_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = spawn_phone(cx, &dir);
    in_place_form(&mut h);
    h.click_on("phone-spawn-submit");
    let (request, id) = the_spawn(&h.host(&saved_remote()).sent());
    asks_checkout(&mut h, &request);
    let stash = h.center("phone-spawn-checkout-stash");

    h.cx.simulate_click(stash, gpui::Modifiers::none());
    h.cx.simulate_click(stash, gpui::Modifiers::none());
    h.cx.run_until_parked_with_frame();

    let resent = spawn_requests(&h.host(&saved_remote()).sent());
    assert_eq!(resent.len(), 1, "one resend: {resent:?}");
    assert_eq!(resent[0].request_id.as_deref(), Some(id.as_str()));
    assert!(spawning_toast(&mut h, &id), "the spawn is still out");
    assert!(drawn(&mut h, "phone-spawn"), "the page waits for it");
}
