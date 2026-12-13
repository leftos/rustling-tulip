//! The phone's spawn form: the hosts it offers a spawn, and where a spawn
//! it sends lands.

use crate::support;

use daemon_client::device_tokens::DeviceTokenStore as _;
use protocol::{
    ClientMessage, DaemonMessage, SessionMode, SpawnRequest, SpawnTarget, WorktreeReusePolicy,
};
use rustling_tulip_native::phone::PhoneRoot;
use rustling_tulip_native::target::HostKey;
use serde_json::json;
use support::{Harness, REMOTE, TestDir, repo, saved_remote, seed_ui, session};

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

/// A phone with the saved [`REMOTE`] open, listing repo `r1`; nothing it
/// sent is left unread.
fn spawn_phone<'a>(cx: &'a mut gpui::TestAppContext, dir: &TestDir) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    let mut host = h.host(&saved_remote());
    host.connect();
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    host.sent();
    h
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
    h.cx.run_until_parked();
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
