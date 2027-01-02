//! Tests of a gate log's outline and its numbered lines.

use super::super::*;
use super::support::assert_round_trip;

#[test]
fn a_gate_log_stage_round_trips_and_leaves_out_what_it_has_not() {
    let open: GateLogStage = assert_round_trip(
        r#"{"kind":"set_up","label":"builder@box-1","line":3,"took_ms":1200,"open_since_ms":4000}"#,
    );
    assert_eq!(open.kind, GateLogStageKind::SetUp);
    assert_eq!(open.label.as_deref(), Some("builder@box-1"));
    assert_eq!(open.open_since_ms, Some(4000));
    for kind in ["waited", "command", "brought_back"] {
        let done: GateLogStage =
            assert_round_trip(&format!(r#"{{"kind":"{kind}","line":0,"took_ms":5}}"#));
        assert_eq!((done.label, done.open_since_ms), (None, None), "{kind}");
    }
}

#[test]
fn a_gate_log_failure_program_and_line_round_trip() {
    let failure: GateLogFailure = assert_round_trip(
        r#"{"title":"store::tests::keeps_order","line":17,"lines":60,"at_ms":9000}"#,
    );
    assert_eq!((failure.line, failure.lines), (17, 60));
    let program: GateLogProgram =
        assert_round_trip(r#"{"name":"compiler.exe","cpu_ms":695600,"count":9}"#);
    assert_eq!(program.cpu_ms, 695_600);
    for kind in ["command", "note", "verdict"] {
        let line: GateLogLine =
            assert_round_trip(&format!(r#"{{"at_ms":7,"kind":"{kind}","text":"x"}}"#));
        assert_ne!(line.kind, GateLogLineKind::Unknown, "{kind}");
    }
}

#[test]
fn a_gate_log_kind_of_a_newer_build_reads_as_unknown() {
    let stage: GateLogStage =
        serde_json::from_str(r#"{"kind":"rested","line":0,"took_ms":0}"#).expect("a stage");
    assert_eq!(stage.kind, GateLogStageKind::Unknown);
    let line: GateLogLine =
        serde_json::from_str(r#"{"at_ms":0,"kind":"aside","text":""}"#).expect("a line");
    assert_eq!(line.kind, GateLogLineKind::Unknown);
}

#[test]
fn the_gate_log_view_requests_round_trip() {
    let run = r#""pid":42,"started":"2026-11-05T10:00:00.500Z""#;
    let view: ClientMessage = assert_round_trip(&format!(
        r#"{{"type":"view_gate_log",{run},"request_id":"v1"}}"#
    ));
    assert!(matches!(
        view,
        ClientMessage::ViewGateLog { pid: 42, request_id: Some(id), .. } if id == "v1"
    ));
    let bare: ClientMessage = assert_round_trip(&format!(r#"{{"type":"view_gate_log",{run}}}"#));
    assert!(matches!(
        bare,
        ClientMessage::ViewGateLog {
            request_id: None,
            ..
        }
    ));
    let stop: ClientMessage = assert_round_trip(&format!(r#"{{"type":"unview_gate_log",{run}}}"#));
    assert!(matches!(stop, ClientMessage::UnviewGateLog { pid: 42, .. }));
    let read: ClientMessage = assert_round_trip(&format!(
        r#"{{"type":"read_gate_log_lines",{run},"first":7,"count":9,"request_id":"r1"}}"#
    ));
    assert!(matches!(
        read,
        ClientMessage::ReadGateLogLines { first: 7, count: 9, request_id, .. } if request_id == "r1"
    ));
}

#[test]
fn a_gate_log_search_round_trips_and_reads_a_left_out_from_as_zero() {
    let run = r#""pid":42,"started":"2026-11-05T10:00:00.500Z""#;
    let asked: ClientMessage = assert_round_trip(&format!(
        r#"{{"type":"find_in_gate_log",{run},"query":"disk","from":12,"request_id":"f1"}}"#
    ));
    assert!(matches!(
        asked,
        ClientMessage::FindInGateLog { pid: 42, query, from: 12, request_id, .. }
            if query == "disk" && request_id == "f1"
    ));
    let bare: ClientMessage = serde_json::from_str(&format!(
        r#"{{"type":"find_in_gate_log",{run},"query":"disk","request_id":"f2"}}"#
    ))
    .expect("a search");
    assert!(matches!(bare, ClientMessage::FindInGateLog { from: 0, .. }));
}

#[test]
fn gate_log_matches_round_trip() {
    let run = r#""pid":42,"started":"2026-11-05T10:00:00.500Z""#;
    let found: DaemonMessage = assert_round_trip(&format!(
        r#"{{"type":"gate_log_matches",{run},"request_id":"f1","lines":[3,9],"searched":10,"more":true}}"#
    ));
    assert!(matches!(
        found,
        DaemonMessage::GateLogMatches { pid: 42, request_id, lines, searched: 10, more: true, .. }
            if lines == [3, 9] && request_id == "f1"
    ));
}

#[test]
fn a_gate_log_outline_round_trips_and_leaves_out_an_unknown_start() {
    let run = r#""pid":42,"started":"2026-11-05T10:00:00.500Z""#;
    let rest = r#""stages":[{"kind":"command","line":0,"took_ms":5}],"failures":[{"title":"a","line":1,"lines":2,"at_ms":3}],"more_failures":true,"programs":[{"name":"a.exe","cpu_ms":1,"count":1}]"#;
    let begun: DaemonMessage = assert_round_trip(&format!(
        r#"{{"type":"gate_log_outline",{run},"begun_at":"2026-11-05T10:00:01Z",{rest}}}"#
    ));
    assert!(matches!(
        begun,
        DaemonMessage::GateLogOutline { pid: 42, begun_at: Some(_), stages, failures, more_failures: true, programs, .. }
            if (stages.len(), failures.len(), programs.len()) == (1, 1, 1)
    ));
    let bare: DaemonMessage =
        assert_round_trip(&format!(r#"{{"type":"gate_log_outline",{run},{rest}}}"#));
    assert!(matches!(
        bare,
        DaemonMessage::GateLogOutline { begun_at: None, .. }
    ));
}

#[test]
fn gate_log_lines_round_trip_and_leave_out_no_request_id() {
    let run = r#""pid":42,"started":"2026-11-05T10:00:00.500Z""#;
    let lines = r#""first":3,"lines":[{"at_ms":1,"kind":"command","text":"x"}],"total":4"#;
    let asked: DaemonMessage = assert_round_trip(&format!(
        r#"{{"type":"gate_log_lines",{run},{lines},"reset":false,"request_id":"r1"}}"#
    ));
    assert!(matches!(
        asked,
        DaemonMessage::GateLogLines { first: 3, lines, total: 4, reset: false, request_id: Some(id), .. }
            if lines.len() == 1 && id == "r1"
    ));
    let sent: DaemonMessage = assert_round_trip(&format!(
        r#"{{"type":"gate_log_lines",{run},{lines},"reset":true}}"#
    ));
    assert!(matches!(
        sent,
        DaemonMessage::GateLogLines {
            reset: true,
            request_id: None,
            ..
        }
    ));
}
