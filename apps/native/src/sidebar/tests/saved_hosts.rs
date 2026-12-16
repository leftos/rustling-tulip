//! Saved hosts, the tracked performance sessions and the session counts of
//! hosts.

use super::*;

fn tailnet_host(name: &str, port: u16) -> SavedHost {
    SavedHost {
        kind: crate::connection_picker::HostKind::Tailnet,
        name: name.to_owned(),
        port,
        remote_command: None,
        host_fingerprint: None,
        enabled: true,
    }
}

fn ssh_host(name: &str, remote_command: Option<&str>) -> SavedHost {
    SavedHost {
        kind: crate::connection_picker::HostKind::Ssh,
        name: name.to_owned(),
        port: 0,
        remote_command: remote_command.map(str::to_owned),
        host_fingerprint: None,
        enabled: true,
    }
}

#[test]
fn a_disabled_saved_host_round_trips() {
    let dir = TestDir::new("disabled-saved-host");
    let off = SavedHost {
        enabled: false,
        ..tailnet_host("box.tail1234.ts.net", 9443)
    };
    let state = UiState {
        saved_hosts: vec![off, ssh_host("devbox", None)],
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0), state, "the flag survives the load");
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
            .expect("JSON");
    assert_eq!(
        file["saved_hosts"],
        json!([
            { "name": "box.tail1234.ts.net", "port": 9443, "enabled": false },
            { "kind": "ssh", "name": "devbox" },
        ]),
        "only a disabled host writes the flag"
    );
}

#[test]
fn ssh_saved_host_round_trips_with_kind_and_remote_command() {
    let dir = TestDir::new("ssh-saved-hosts");
    let devbox = ssh_host("Me@DevBox:2222", Some("C:\\rt\\rustling-tulipd.exe bridge"));
    let state = UiState {
        saved_hosts: vec![devbox, ssh_host("devbox", None)],
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0), state, "kept exactly as typed");
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
            .expect("JSON");
    assert_eq!(
        file["saved_hosts"][0],
        json!({
            "kind": "ssh",
            "name": "Me@DevBox:2222",
            "remote_command": "C:\\rt\\rustling-tulipd.exe bridge",
        })
    );
    assert_eq!(
        file["saved_hosts"][1],
        json!({ "kind": "ssh", "name": "devbox" }),
        "no port and no remote command"
    );
}

#[test]
fn an_unknown_kind_is_dropped_on_load() {
    let dir = TestDir::new("unknown-host-kind");
    let file = json!({
        "saved_hosts": [
            { "kind": "mosh", "name": "devbox" },
            { "kind": "ssh", "name": "devbox" },
            { "kind": "ssh", "name": "-oProxyCommand=calc" },
            { "kind": "ssh", "name": "devbox", "port": 22, "remote_command": " " },
        ],
    });
    std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(
        loaded.saved_hosts,
        [ssh_host("devbox", None), ssh_host("devbox", None)],
        "an unknown kind and a refused host string are dropped; a stray port and a blank command are not kept"
    );
}

#[test]
fn a_record_without_kind_is_tailnet() {
    let dir = TestDir::new("host-kind-default");
    let host = json!({ "name": "box.tail1234.ts.net", "port": 9443 });
    let file = json!({ "saved_hosts": [host.clone()] });
    std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
    let loaded = load_ui_state(&dir.0);
    let tailnet = tailnet_host("box.tail1234.ts.net", 9443);
    assert_eq!(loaded.saved_hosts, std::slice::from_ref(&tailnet));
    save_ui_state(&dir.0, &loaded).expect("save");
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
            .expect("JSON");
    assert_eq!(
        saved["saved_hosts"][0], host,
        "a tailnet record is written without a kind"
    );
}

#[test]
fn a_saved_ssh_host_without_a_host_fingerprint_loads_and_resaves_unchanged() {
    let dir = TestDir::new("ssh-host-without-fingerprint");
    let file = json!({ "saved_hosts": [{ "kind": "ssh", "name": "me@box" }] });
    std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(
        loaded.saved_hosts,
        [ssh_host("me@box", None)],
        "a record without a host key loads with none"
    );
    save_ui_state(&dir.0, &loaded).expect("save");
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
            .expect("JSON");
    assert!(
        saved["saved_hosts"][0].get("host_fingerprint").is_none(),
        "a record without one writes no key: {saved}"
    );
}

#[test]
fn a_saved_ssh_host_fingerprint_round_trips() {
    let dir = TestDir::new("ssh-host-fingerprint");
    let file = json!({
        "saved_hosts": [{ "kind": "ssh", "name": "me@box", "host_fingerprint": "SHA256:abc" }],
    });
    std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
    let loaded = load_ui_state(&dir.0);
    let record = SavedHost {
        host_fingerprint: Some("SHA256:abc".to_owned()),
        ..ssh_host("me@box", None)
    };
    assert_eq!(loaded.saved_hosts, [record]);
    save_ui_state(&dir.0, &loaded).expect("save");
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
            .expect("JSON");
    assert_eq!(saved["saved_hosts"][0], file["saved_hosts"][0]);
}

#[test]
fn saved_hosts_round_trip() {
    let dir = TestDir::new("saved-hosts");
    let state = UiState {
        saved_hosts: vec![
            tailnet_host("box.tail1234.ts.net", 9443),
            tailnet_host("laptop.tail1234.ts.net", 8787),
        ],
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0), state);
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
            .expect("JSON");
    assert_eq!(
        file["saved_hosts"][1],
        json!({ "name": "laptop.tail1234.ts.net", "port": 8787 })
    );

    std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
    assert_eq!(
        load_ui_state(&dir.0).saved_hosts,
        [] as [SavedHost; 0],
        "absent is no saved host"
    );
}

#[test]
fn ui_state_without_perf_tracked_loads_as_default() {
    let dir = TestDir::new("perf-tracked-v0-5-1-alpha");
    let file = v0_5_1_alpha_ui_file();
    assert!(file.get("perf_tracked").is_none(), "a released shape");
    let ui = load_released(&dir, &file);
    assert_eq!(ui.perf_tracked, None, "absent is This PC alone");
}

#[test]
fn perf_tracked_round_trips() {
    for (name, tracked) in [
        (
            "perf-tracked-two",
            vec!["local".to_owned(), "box".to_owned()],
        ),
        ("perf-tracked-none", Vec::new()),
    ] {
        let dir = TestDir::new(name);
        let state = UiState {
            perf_tracked: Some(tracked.clone()),
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0).perf_tracked, Some(tracked));
    }
}

#[test]
fn host_session_counts_round_trip() {
    let dir = TestDir::new("host-session-counts");
    let state = UiState {
        host_session_counts: BTreeMap::from([
            ("box.tail1234.ts.net".to_owned(), 3),
            ("laptop.tail1234.ts.net".to_owned(), 0),
        ]),
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0), state);
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
            .expect("JSON");
    assert_eq!(
        file["host_session_counts"],
        json!({ "box.tail1234.ts.net": 3, "laptop.tail1234.ts.net": 0 })
    );
    std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
    assert!(
        load_ui_state(&dir.0).host_session_counts.is_empty(),
        "absent is no host recorded"
    );
}

#[test]
fn set_host_session_count_reports_a_change_only() {
    let mut model = SidebarModel::default();
    let host = "box.tail1234.ts.net";
    assert_eq!(model.host_session_count(host), None);
    assert!(model.set_host_session_count(host, 2), "first record");
    assert!(!model.set_host_session_count(host, 2), "same value");
    assert!(model.set_host_session_count(host, 0), "changed");
    assert_eq!(model.host_session_count(host), Some(0));
    assert_eq!(model.host_session_count("other.tail1234.ts.net"), None);
    assert!(model.forget_host_session_count(host), "dropped");
    assert!(!model.forget_host_session_count(host), "nothing left");
    assert_eq!(model.host_session_count(host), None);
}

#[test]
fn a_hand_edited_bad_saved_host_is_dropped_on_load() {
    let dir = TestDir::new("bad-saved-hosts");
    let file = json!({
        "sidebar_collapsed": true,
        "saved_hosts": [
            { "name": "box.tail1234.ts.net", "port": 9443 },
            { "name": "evil.example/ws", "port": 8787 },
            { "name": "user@box.tail1234.ts.net", "port": 8787 },
            { "name": "box", "port": 8787 },
            { "name": "zero.tail1234.ts.net", "port": 0 },
            { "name": "big.tail1234.ts.net", "port": 70000 },
            { "name": "Up.Tail1234.ts.net.", "port": 8787 },
            "not a host",
        ],
    });
    std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(loaded.sidebar_collapsed, "the rest of the file still loads");
    assert_eq!(
        loaded.saved_hosts,
        [
            tailnet_host("box.tail1234.ts.net", 9443),
            tailnet_host("up.tail1234.ts.net", 8787),
        ],
        "only the hosts whose name passes the DNS check and whose port is 1 to 65535 stay"
    );
}
