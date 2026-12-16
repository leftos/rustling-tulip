//! Fixtures and checks that several test files use.

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::super::*;

pub(super) fn dashboard_time(minute: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_790_000_000 + minute * 60, 0).expect("valid timestamp")
}

pub(super) fn sample_tab() -> TabEntry {
    TabEntry {
        id: "tab-1".to_string(),
        name: "Main".to_string(),
        content: TabContent::Grid {
            grid: GridNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.6,
                first: Box::new(GridNode::Pane {
                    pane_id: "p1".to_string(),
                    session_id: Some("s1".to_string()),
                    host: None,
                    follow: None,
                }),
                second: Box::new(GridNode::Split {
                    direction: SplitDirection::Vertical,
                    ratio: 0.5,
                    first: Box::new(GridNode::Pane {
                        pane_id: "p2".to_string(),
                        session_id: None,
                        host: None,
                        follow: None,
                    }),
                    second: Box::new(GridNode::Pane {
                        pane_id: "p3".to_string(),
                        session_id: Some("s3".to_string()),
                        host: None,
                        follow: None,
                    }),
                }),
            },
        },
        created_at: DateTime::from_timestamp(1_700_000_000, 0).expect("valid timestamp"),
        picked_layout: None,
    }
}

/// Decode `json` as `T` and check it re-encodes to the same JSON value.
pub(super) fn assert_round_trip<T: Serialize + serde::de::DeserializeOwned>(json: &str) -> T {
    let decoded: T = serde_json::from_str(json).expect("decode contract json");
    let expected: serde_json::Value = serde_json::from_str(json).expect("contract is json");
    assert_eq!(
        serde_json::to_value(&decoded).expect("encode"),
        expected,
        "re-encoding changes the wire shape"
    );
    decoded
}

pub(super) const IMPORTED_ENTRY_PREFIX: &str = r#"{"session_id":"s1","label":"","kind":"standalone","mode":"plain_shell",
        "agent":null,"spawn_config":null,"members":[],"workspace_id":null,"primary_cwd":"D:\\",
        "current_cwd":"D:\\","program_name":"pwsh","started_at":"2026-09-27T10:31:00Z",
        "ended_at":"2026-09-27T10:31:05Z","end":{"type":"tracer_lost"},"conversation_id":null,
        "source":"tracer_log","recovered_at":null"#;

/// A minimal snapshot a daemon that predates `status_since` sends.
pub(super) const SNAPSHOT_WITHOUT_STATUS_SINCE: &str = r#"{"id":"s1","label":"repo","kind":"single","members":[],"status":"awaiting_input","mode":"interactive","started_at":"2026-01-01T00:00:00Z","exit_code":null,"metrics":{"input_tokens":0,"output_tokens":0,"cost_usd":0.0,"last_activity_at":null},"recent_actions":[],"agent":"claude"}"#;

pub(super) fn claude_id() -> AgentId {
    AgentId("claude".to_owned())
}

pub(super) fn option_values(pairs: &[(&str, OptionValue)]) -> OptionValues {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

pub(super) fn text(value: &str) -> OptionValue {
    OptionValue::Text(value.to_owned())
}

/// Claude on `DeepSeek`, one of each kind of value.
pub(super) fn deepseek_selection() -> AgentSelection {
    AgentSelection {
        agent: claude_id(),
        options: option_values(&[
            ("provider", text("deepseek")),
            ("model", OptionValue::Null),
            ("sandbox", OptionValue::Bool(true)),
        ]),
    }
}
