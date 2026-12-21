//! Tests of tailing and fetching files, host paths, path stats and folder listings.

use super::super::*;

#[test]
fn tail_file_round_trips() {
    let msg = ClientMessage::TailFile {
        session_id: "s1".to_string(),
        path: "C:/repo/build.log".to_string(),
        request_id: Some("req-tail".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"tail_file""#), "{json}");
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::TailFile {
            session_id,
            path,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(path, "C:/repo/build.log");
            assert_eq!(request_id.as_deref(), Some("req-tail"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare: ClientMessage =
        serde_json::from_str(r#"{"type":"tail_file","session_id":"s1","path":"x.log"}"#)
            .expect("a request id is optional");
    assert!(matches!(
        bare,
        ClientMessage::TailFile {
            request_id: None,
            ..
        }
    ));
}

#[test]
fn untail_file_round_trips() {
    let msg = ClientMessage::UntailFile {
        session_id: "s1".to_string(),
        path: "x.log".to_string(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"untail_file","session_id":"s1","path":"x.log"}"#
    );
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::UntailFile { session_id, path } => {
            assert_eq!((session_id.as_str(), path.as_str()), ("s1", "x.log"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn fetch_folder_round_trips() {
    let msg = ClientMessage::FetchFolder {
        id: "f1".to_string(),
        repo_id: "r1".to_string(),
        worktree_path: Some("C:/wt/a".to_string()),
        path: "src/ui".to_string(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"fetch_folder""#), "{json}");
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::FetchFolder {
            id,
            repo_id,
            worktree_path,
            path,
        } => {
            assert_eq!((id.as_str(), repo_id.as_str()), ("f1", "r1"));
            assert_eq!(worktree_path.as_deref(), Some("C:/wt/a"));
            assert_eq!(path, "src/ui");
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare: ClientMessage =
        serde_json::from_str(r#"{"type":"fetch_folder","id":"f2","repo_id":"r1","path":""}"#)
            .expect("a worktree path is optional");
    assert!(matches!(
        bare,
        ClientMessage::FetchFolder { worktree_path: None, ref path, .. } if path.is_empty()
    ));

    let started = DaemonMessage::FolderFetchStarted {
        id: "f1".to_string(),
        resolved_path: r"\\?\C:\repo\src\ui".to_string(),
        files: 12,
        bytes: 4096,
    };
    let json = serde_json::to_string(&started).expect("serialize");
    assert!(json.contains(r#""type":"folder_fetch_started""#), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::FolderFetchStarted {
            id,
            resolved_path,
            files,
            bytes,
        } => {
            assert_eq!(id, "f1");
            assert_eq!(resolved_path, r"\\?\C:\repo\src\ui");
            assert_eq!((files, bytes), (12, 4096));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn host_path_messages_round_trip() {
    let rows = [
        (
            ClientMessage::FetchHostFile {
                id: "h1".to_string(),
                path: r"C:\Users\me\notes.txt".to_string(),
            },
            "fetch_host_file",
        ),
        (
            ClientMessage::FetchHostFolder {
                id: "h2".to_string(),
                path: "/home/me/logs".to_string(),
            },
            "fetch_host_folder",
        ),
        (
            ClientMessage::StatHostPath {
                id: "h3".to_string(),
                path: "/etc/hosts".to_string(),
            },
            "stat_host_path",
        ),
    ];
    for (msg, tag) in rows {
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(&format!(r#""type":"{tag}""#)), "{json}");
        let back = serde_json::from_str::<ClientMessage>(&json).expect("deserialize");
        let fields = |m: &ClientMessage| match m {
            ClientMessage::FetchHostFile { id, path }
            | ClientMessage::FetchHostFolder { id, path }
            | ClientMessage::StatHostPath { id, path } => (id.clone(), path.clone()),
            other => panic!("unexpected variant: {other:?}"),
        };
        assert_eq!(fields(&back), fields(&msg), "{json}");
        assert_eq!(
            std::mem::discriminant(&back),
            std::mem::discriminant(&msg),
            "{json}"
        );
    }
    assert_eq!(FEATURE_HOST_PATHS, "host_paths");
}

#[test]
fn stat_paths_and_path_stats_round_trip() {
    let targets = vec![
        StatTarget::Repo {
            repo_id: "r1".to_string(),
            worktree_path: Some("C:/wt/x".to_string()),
            path: "docs/My".to_string(),
        },
        StatTarget::Host {
            path: "D:/clips/My Draft 1.mp4".to_string(),
        },
    ];
    let msg = ClientMessage::StatPaths {
        id: "s1".to_string(),
        targets: targets.clone(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"stat_paths""#), "{json}");
    assert!(json.contains(r#""type":"repo""#), "{json}");
    assert!(json.contains(r#""type":"host""#), "{json}");
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::StatPaths { id, targets: back } => {
            assert_eq!(id, "s1");
            assert_eq!(back, targets);
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    let stats = vec![
        PathStatEntry {
            kind: PathKind::Missing,
            size: 0,
            modified: None,
        },
        PathStatEntry {
            kind: PathKind::File,
            size: 7,
            modified: Some(1_700_000_000_123),
        },
    ];
    let answer = DaemonMessage::PathStats {
        id: "s1".to_string(),
        stats: stats.clone(),
    };
    let json = serde_json::to_string(&answer).expect("serialize");
    assert!(json.contains(r#""type":"path_stats""#), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::PathStats { id, stats: back } => {
            assert_eq!(id, "s1");
            assert_eq!(back, stats);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"path_stats","id":"s2","stats":[{"kind":"dir","size":0}]}"#;
    match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
        DaemonMessage::PathStats { stats, .. } => assert_eq!(
            stats,
            [PathStatEntry {
                kind: PathKind::Dir,
                size: 0,
                modified: None,
            }]
        ),
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn a_stat_target_of_an_unknown_type_decodes_as_unknown() {
    let json = r#"{"type":"stat_paths","id":"s1","targets":[
            {"type":"repo","repo_id":"r1","path":"src"},
            {"type":"bucket","name":"b"},
            {"type":"host","path":"/etc/hosts"}
        ]}"#;
    match serde_json::from_str::<ClientMessage>(json).expect("deserialize") {
        ClientMessage::StatPaths { id, targets } => {
            assert_eq!(id, "s1");
            assert_eq!(
                targets,
                [
                    StatTarget::Repo {
                        repo_id: "r1".to_string(),
                        worktree_path: None,
                        path: "src".to_string(),
                    },
                    StatTarget::Unknown,
                    StatTarget::Host {
                        path: "/etc/hosts".to_string(),
                    },
                ]
            );
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn stat_path_and_path_stat_round_trip() {
    let msg = ClientMessage::StatPath {
        id: "s1".to_string(),
        repo_id: "r1".to_string(),
        worktree_path: None,
        path: "src".to_string(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"stat_path""#), "{json}");
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::StatPath {
            id,
            repo_id,
            worktree_path,
            path,
        } => {
            assert_eq!((id.as_str(), repo_id.as_str()), ("s1", "r1"));
            assert_eq!(worktree_path, None);
            assert_eq!(path, "src");
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    for (kind, wire) in [
        (PathKind::File, "file"),
        (PathKind::Dir, "dir"),
        (PathKind::Missing, "missing"),
        (PathKind::Other, "other"),
    ] {
        let stat = DaemonMessage::PathStat {
            id: "s1".to_string(),
            kind,
            size: 7,
            modified: Some(1_700_000_000_123),
        };
        let json = serde_json::to_string(&stat).expect("serialize");
        assert!(json.contains(r#""type":"path_stat""#), "{json}");
        assert!(json.contains(&format!(r#""kind":"{wire}""#)), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::PathStat {
                id,
                kind: back,
                size,
                modified,
            } => {
                assert_eq!((id.as_str(), back, size), ("s1", kind, 7));
                assert_eq!(modified, Some(1_700_000_000_123));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }
}

#[test]
fn path_stat_carries_its_modified_time() {
    let stat = DaemonMessage::PathStat {
        id: "s1".to_string(),
        kind: PathKind::File,
        size: 7,
        modified: Some(-1_700_000_000_123),
    };
    let json = serde_json::to_string(&stat).expect("serialize");
    assert!(json.contains(r#""modified":-1700000000123"#), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::PathStat {
            kind,
            size,
            modified,
            ..
        } => {
            assert_eq!(
                (kind, size, modified),
                (PathKind::File, 7, Some(-1_700_000_000_123))
            );
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    let bare: DaemonMessage =
        serde_json::from_str(r#"{"type":"path_stat","id":"s1","kind":"file","size":7}"#)
            .expect("a stat without modified decodes");
    match bare {
        DaemonMessage::PathStat {
            kind,
            size,
            modified,
            ..
        } => {
            assert_eq!((kind, size, modified), (PathKind::File, 7, None));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn list_session_folders_and_session_folders_round_trip() {
    let msg = ClientMessage::ListSessionFolders {
        id: "l1".to_string(),
        session_id: "s1".to_string(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"list_session_folders""#), "{json}");
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::ListSessionFolders { id, session_id } => {
            assert_eq!((id.as_str(), session_id.as_str()), ("l1", "s1"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    let folder = SessionFolder {
        repo_id: "r1".to_string(),
        repo_name: "repo".to_string(),
        path: "X:/dev/repo.wt/a/repo".to_string(),
    };
    let answer = DaemonMessage::SessionFolders {
        id: "l1".to_string(),
        folders: vec![folder.clone()],
        error: Some("git failed".to_string()),
    };
    let json = serde_json::to_string(&answer).expect("serialize");
    assert!(json.contains(r#""type":"session_folders""#), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::SessionFolders { id, folders, error } => {
            assert_eq!(id, "l1");
            assert_eq!(folders, [folder]);
            assert_eq!(error.as_deref(), Some("git failed"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    let without_error: DaemonMessage =
        serde_json::from_str(r#"{"type":"session_folders","id":"l1","folders":[]}"#)
            .expect("a missing error decodes as none");
    assert!(matches!(
        without_error,
        DaemonMessage::SessionFolders { error: None, .. }
    ));
}

#[test]
fn get_host_info_and_host_info_round_trip() {
    let msg = ClientMessage::GetHostInfo {
        id: "i1".to_string(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"get_host_info""#), "{json}");
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::GetHostInfo { id } => assert_eq!(id, "i1"),
        other => panic!("unexpected variant: {other:?}"),
    }

    for (os, wire) in [
        (HostOsKind::Windows, "windows"),
        (HostOsKind::MacOs, "macos"),
        (HostOsKind::Linux, "linux"),
    ] {
        let info = DaemonMessage::HostInfo {
            id: "i1".to_string(),
            os,
            home: Some("/home/me".to_string()),
            roots: vec!["/".to_string()],
        };
        let json = serde_json::to_string(&info).expect("serialize");
        assert!(json.contains(r#""type":"host_info""#), "{json}");
        assert!(json.contains(&format!(r#""os":"{wire}""#)), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::HostInfo {
                id,
                os: back,
                home,
                roots,
            } => {
                assert_eq!((id.as_str(), back), ("i1", os));
                assert_eq!(home.as_deref(), Some("/home/me"));
                assert_eq!(roots, ["/"]);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }
    assert_eq!(FEATURE_HOST_BROWSE, "host_browse");
}

#[test]
fn an_unknown_host_info_os_reads_as_unknown() {
    let info: DaemonMessage = serde_json::from_str(
        r#"{"type":"host_info","id":"i1","os":"plan9","home":null,"roots":[]}"#,
    )
    .expect("an unknown os decodes in place");
    assert!(matches!(
        info,
        DaemonMessage::HostInfo {
            os: HostOsKind::Unknown,
            home: None,
            ..
        }
    ));
}

#[test]
fn list_dir_round_trips_and_defaults_its_cursor_and_limit() {
    let msg = ClientMessage::ListDir {
        id: "d1".to_string(),
        path: r"C:\Users".to_string(),
        cursor: Some("1notes.txt\0notes.txt".to_string()),
        limit: Some(500),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"list_dir""#), "{json}");
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::ListDir {
            id,
            path,
            cursor,
            limit,
        } => {
            assert_eq!((id.as_str(), path.as_str()), ("d1", r"C:\Users"));
            assert_eq!(cursor.as_deref(), Some("1notes.txt\0notes.txt"));
            assert_eq!(limit, Some(500));
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    let bare: ClientMessage = serde_json::from_str(r#"{"type":"list_dir","id":"d1","path":"/"}"#)
        .expect("a missing cursor and limit decode as none");
    assert!(matches!(
        bare,
        ClientMessage::ListDir {
            cursor: None,
            limit: None,
            ..
        }
    ));
}

#[test]
fn dir_listing_round_trips_and_defaults_its_cursor_and_error() {
    let entry = DirEntry {
        name: "notes.txt".to_string(),
        kind: PathKind::File,
        size: 7,
        modified: Some(1_700_000_000_000),
        link: true,
        hidden: true,
    };
    let answer = DaemonMessage::DirListing {
        id: "d1".to_string(),
        path: "/home/me".to_string(),
        entries: vec![entry.clone()],
        next_cursor: Some("1notes.txt\0notes.txt".to_string()),
        error: Some("nope".to_string()),
    };
    let json = serde_json::to_string(&answer).expect("serialize");
    assert!(json.contains(r#""type":"dir_listing""#), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::DirListing {
            id,
            path,
            entries,
            next_cursor,
            error,
        } => {
            assert_eq!((id.as_str(), path.as_str()), ("d1", "/home/me"));
            assert_eq!(entries, [entry]);
            assert_eq!(next_cursor.as_deref(), Some("1notes.txt\0notes.txt"));
            assert_eq!(error.as_deref(), Some("nope"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    let bare: DaemonMessage = serde_json::from_str(
        r#"{"type":"dir_listing","id":"d1","path":"/","entries":[
                {"name":"a","kind":"dir","size":0,"modified":null}]}"#,
    )
    .expect("a missing cursor, error, link and hidden decode as defaults");
    match bare {
        DaemonMessage::DirListing {
            entries,
            next_cursor: None,
            error: None,
            ..
        } => {
            assert_eq!(entries.len(), 1);
            assert!(!entries[0].link && !entries[0].hidden, "{entries:?}");
            assert_eq!(entries[0].kind, PathKind::Dir);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn an_unknown_path_kind_reads_as_unknown() {
    let stat: DaemonMessage =
        serde_json::from_str(r#"{"type":"path_stat","id":"s1","kind":"socket","size":0}"#)
            .expect("an unknown kind decodes in place");
    assert!(matches!(
        stat,
        DaemonMessage::PathStat {
            kind: PathKind::Unknown,
            size: 0,
            ..
        }
    ));
}

#[test]
fn file_tail_round_trips() {
    let msg = DaemonMessage::FileTail {
        session_id: "s1".to_string(),
        path: "x.log".to_string(),
        data_b64: "aGk=".to_string(),
        offset: 65_536,
        reset: true,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"file_tail""#), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::FileTail {
            session_id,
            path,
            data_b64,
            offset,
            reset,
        } => {
            assert_eq!((session_id.as_str(), path.as_str()), ("s1", "x.log"));
            assert_eq!((data_b64.as_str(), offset, reset), ("aGk=", 65_536, true));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let no_reset: DaemonMessage = serde_json::from_str(
        r#"{"type":"file_tail","session_id":"s1","path":"x.log","data_b64":"","offset":0}"#,
    )
    .expect("reset defaults");
    assert!(matches!(
        no_reset,
        DaemonMessage::FileTail { reset: false, .. }
    ));
}

#[test]
fn a_tool_entry_carries_tail_paths_only_when_it_has_some() {
    let bare = r#"{"kind":"tool","id":"t","name":"Bash","summary":"ls","input":"{}"}"#;
    let decoded: ChatEntry = serde_json::from_str(bare).expect("absent tail_paths decode");
    let ChatEntry::Tool { tail_paths, .. } = &decoded else {
        panic!("unexpected entry: {decoded:?}");
    };
    assert_eq!(*tail_paths, Vec::<String>::new());
    let encoded = serde_json::to_value(&decoded).expect("encode");
    assert!(encoded.get("tail_paths").is_none(), "{encoded}");

    let with = ChatEntry::Tool {
        id: "t".to_string(),
        name: "Bash".to_string(),
        summary: "make > build.log".to_string(),
        input: "{}".to_string(),
        result: None,
        parent_id: None,
        tail_paths: vec!["C:/repo/build.log".to_string()],
        kind: ToolKind::Run,
        script: None,
    };
    let json = serde_json::to_string(&with).expect("encode");
    assert!(
        json.contains(r#""tail_paths":["C:/repo/build.log"]"#),
        "{json}"
    );
    let back: ChatEntry = serde_json::from_str(&json).expect("decode");
    assert!(
        matches!(back, ChatEntry::Tool { tail_paths, .. } if tail_paths == ["C:/repo/build.log"])
    );
}

#[test]
fn tool_kind_round_trips_as_tool_kind_in_snake_case() {
    for (kind, name) in [
        (ToolKind::Read, "read"),
        (ToolKind::Search, "search"),
        (ToolKind::Run, "run"),
        (ToolKind::Script, "script"),
        (ToolKind::Other, "other"),
    ] {
        let entry = ChatEntry::Tool {
            id: "t".to_string(),
            name: "x".to_string(),
            summary: String::new(),
            input: String::new(),
            result: None,
            parent_id: None,
            tail_paths: Vec::new(),
            kind,
            script: None,
        };
        let json = serde_json::to_value(&entry).expect("serialize");
        assert_eq!(json["kind"], "tool", "{json}");
        assert_eq!(json["tool_kind"], name, "{json}");
        let back: ChatEntry = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, entry);
    }
    assert_eq!(ToolKind::default(), ToolKind::Other);
}

#[test]
fn a_script_entry_round_trips_its_facts() {
    let entry = ChatEntry::Tool {
        id: "t".to_string(),
        name: "x".to_string(),
        summary: "Count the lines".to_string(),
        input: String::new(),
        result: None,
        parent_id: None,
        tail_paths: Vec::new(),
        kind: ToolKind::Script,
        script: Some(ScriptFacts {
            description: "Count the lines\nin two files".to_string(),
            eval: Some(12),
            ms: Some(3200),
            error: Some("TypeError: x is not a function".to_string()),
        }),
    };
    let json = serde_json::to_value(&entry).expect("serialize");
    assert_eq!(json["tool_kind"], "script", "{json}");
    assert_eq!(
        json["script"]["description"],
        "Count the lines\nin two files"
    );
    assert_eq!(json["script"]["eval"], 12, "{json}");
    assert_eq!(json["script"]["ms"], 3200, "{json}");
    let back: ChatEntry = serde_json::from_value(json).expect("deserialize");
    assert_eq!(back, entry);

    let bare = ScriptFacts {
        description: "d".to_string(),
        ..ScriptFacts::default()
    };
    let json = serde_json::to_value(&bare).expect("serialize");
    assert_eq!(json, serde_json::json!({"description": "d"}));
}

#[test]
fn a_tool_entry_without_script_facts_decodes_with_none() {
    let old =
        r#"{"kind":"tool","id":"t","name":"Bash","summary":"ls","input":"{}","tool_kind":"run"}"#;
    let decoded: ChatEntry = serde_json::from_str(old).expect("an older entry decodes");
    assert!(
        matches!(
            decoded,
            ChatEntry::Tool {
                kind: ToolKind::Run,
                script: None,
                ..
            }
        ),
        "{decoded:?}"
    );
    let encoded = serde_json::to_value(&decoded).expect("encode");
    assert!(encoded.get("script").is_none(), "{encoded}");
}

#[test]
fn a_tool_entry_without_a_kind_decodes_as_other() {
    let bare = r#"{"kind":"tool","id":"t","name":"Bash","summary":"ls","input":"{}"}"#;
    let decoded: ChatEntry = serde_json::from_str(bare).expect("absent kind decodes");
    assert!(
        matches!(
            decoded,
            ChatEntry::Tool {
                kind: ToolKind::Other,
                ..
            }
        ),
        "{decoded:?}"
    );
}

#[test]
fn an_unknown_tool_kind_decodes_as_unknown() {
    let later = r#"{"kind":"tool","id":"t","name":"Bash","summary":"ls","input":"{}","tool_kind":"teleport"}"#;
    let decoded: ChatEntry = serde_json::from_str(later).expect("an unknown kind decodes");
    assert!(
        matches!(
            decoded,
            ChatEntry::Tool {
                kind: ToolKind::Unknown,
                ..
            }
        ),
        "{decoded:?}"
    );
}

#[test]
fn gate_log_tail_messages_round_trip() {
    let started: chrono::DateTime<chrono::Utc> =
        "2026-10-01T11:00:00.5Z".parse().expect("a moment");
    let tail = ClientMessage::TailGateLog {
        pid: 42,
        started,
        request_id: Some("req-gate".to_owned()),
    };
    let json = serde_json::to_string(&tail).expect("serialize");
    assert!(json.contains(r#""type":"tail_gate_log""#), "{json}");
    let InboundClientMessage::Known(ClientMessage::TailGateLog {
        pid,
        started: back,
        request_id,
    }) = InboundClientMessage::from_json_str(&json).expect("parse")
    else {
        panic!("not a TailGateLog: {json}");
    };
    assert_eq!(
        (pid, back, request_id.as_deref()),
        (42, started, Some("req-gate"))
    );
    let bare = ClientMessage::TailGateLog {
        pid: 42,
        started,
        request_id: None,
    };
    let bare_json = serde_json::to_string(&bare).expect("serialize");
    assert!(!bare_json.contains("request_id"), "{bare_json}");

    let untail = ClientMessage::UntailGateLog { pid: 42, started };
    let json = serde_json::to_string(&untail).expect("serialize");
    assert!(json.contains(r#""type":"untail_gate_log""#), "{json}");
    let InboundClientMessage::Known(ClientMessage::UntailGateLog { pid, started: back }) =
        InboundClientMessage::from_json_str(&json).expect("parse")
    else {
        panic!("not an UntailGateLog: {json}");
    };
    assert_eq!((pid, back), (42, started));

    let chunk = DaemonMessage::GateLogTail {
        pid: 42,
        started,
        data_b64: "aGk=".to_owned(),
        offset: 65_536,
        reset: true,
    };
    let json = serde_json::to_string(&chunk).expect("serialize");
    assert!(json.contains(r#""type":"gate_log_tail""#), "{json}");
    let InboundDaemonMessage::Known(parsed) =
        InboundDaemonMessage::from_json_str(&json).expect("parse")
    else {
        panic!("an unknown daemon message: {json}");
    };
    let DaemonMessage::GateLogTail {
        pid,
        started: back,
        data_b64,
        offset,
        reset,
    } = *parsed
    else {
        panic!("not a GateLogTail: {json}");
    };
    assert_eq!((pid, back), (42, started));
    assert_eq!((data_b64.as_str(), offset, reset), ("aGk=", 65_536, true));
}
