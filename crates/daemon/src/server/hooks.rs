//! The HTTP `/hook` route: agent hook reports, their bearer check and event time.
use super::Hub;
use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

/// Most of a hook body the endpoint reads; anything larger is treated as an
/// empty body and still answered `204`.
const HOOK_BODY_LIMIT: usize = 1 << 20;

/// `POST /hook/{session_id}` — one agent hook event for a session, from a
/// hook-driven agent session.
///
/// Auth mirrors `/shutdown`: the daemon's own token as a bearer, compared in
/// constant time. The answer is `204` for any authenticated request, whatever
/// the body holds and whether or not the session exists, since the shim
/// ignores it and a rejected event must never hold up the agent.
///
/// The session's hook plugin reads the body (see
/// [`crate::hook_status::deliver`]): a live line goes to the session's
/// live-line channel, untouched by the ordering below, and any other event is
/// mapped and applied. An event for a
/// session id the registry does not hold yet is held raw in
/// [`crate::hook_status::PendingHooks`], then mapped and applied when the
/// spawn inserts the record: the tracer starts the child, whose hooks fire at
/// once, before the daemon has inserted the record, and only the record says
/// which plugin maps them.
///
/// The body is read at most 1 MiB; a larger or unreadable body is treated as
/// empty. A body that is not a JSON object, or an event the mapping does not
/// know, changes nothing and does not order the session.
///
/// Async hooks finish out of order, so the event is applied only when its
/// `X-RT-Hook-Time` (nanoseconds since the epoch) is strictly newer than the
/// last one applied for the session. A missing or unparsable time is the
/// oldest possible and is dropped.
///
/// The event's source (`X-RT-Hook-Source: user` from the user-layer shim,
/// else injected) travels with it on every route, held or not, and the same
/// user-layer rules run on each ([`crate::hook_status::deliver`] live,
/// [`crate::hook_status::PendingHooks::insert_with_pending`] on replay): a
/// user-layer event from another conversation below a hook-driven shell is
/// dropped, and a user-layer `SessionStart` for a plain shell with no hook
/// agent first promotes the shell, as a screen sighting would but without a
/// discovery waiter, so the event maps; any other user-layer event on such a
/// shell maps to nothing, as before.
///
/// An elevated daemon first refuses a peer below its integrity with `403`
/// ([`super::loopback_door`]).
pub(super) async fn hook_handler(
    State(hub): State<Hub>,
    peer: super::PeerInfo,
    AxumPath(session_id): AxumPath<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(refusal) = super::loopback_door(&hub, peer).await {
        return super::refused_peer_response(&refusal);
    }
    let Some(token) = presented_bearer(&headers) else {
        log_unapplied(&session_id, "missing bearer token");
        return (StatusCode::UNAUTHORIZED, "missing bearer token").into_response();
    };
    if !crate::secret::constant_time_eq(token.as_bytes(), hub.auth_token.as_bytes()) {
        log_unapplied(&session_id, "bad bearer token");
        return (StatusCode::UNAUTHORIZED, "bad bearer token").into_response();
    }
    let body = axum::body::to_bytes(body, HOOK_BODY_LIMIT)
        .await
        .unwrap_or_else(|_| Bytes::new());
    let value = match serde_json::from_slice::<serde_json::Value>(&body) {
        Ok(value) if value.is_object() => value,
        _ => {
            log_unapplied(&session_id, "the body is not a JSON object");
            return StatusCode::NO_CONTENT.into_response();
        }
    };
    let event = value
        .get("hook_event_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    tracing::debug!(
        target: "status_trace",
        session = %session_id,
        event,
        "hook received"
    );
    let hook_headers = crate::hook_status::HookHeaders {
        time: hook_time(&headers),
        source: hook_source(&headers),
    };
    let Some(record) = hub.sessions.get(&session_id) else {
        // A spawn may have started the child — whose hooks fire from its
        // argv — before its record is inserted. Hold the event for the
        // insertion instead of dropping it on the floor.
        tracing::debug!(
            target: "status_trace",
            session = %session_id,
            event,
            reason = "no session of that id is registered yet",
            "hook held for its spawn"
        );
        hub.pending_hooks
            .defer(&hub, &session_id, hook_headers, value, body.len());
        return StatusCode::NO_CONTENT.into_response();
    };
    crate::hook_status::deliver(&hub, &session_id, &record, hook_headers, &value);
    StatusCode::NO_CONTENT.into_response()
}

/// Which hook layer sent the request: a hook in the agent's own user
/// settings (`rt-tracer hook --from-env`) sends `X-RT-Hook-Source: user`; an
/// absent header or any other value is an injected hook.
fn hook_source(headers: &HeaderMap) -> crate::hook_status::HookSource {
    if headers
        .get("x-rt-hook-source")
        .is_some_and(|value| value.as_bytes() == b"user")
    {
        crate::hook_status::HookSource::User
    } else {
        crate::hook_status::HookSource::Injected
    }
}

/// `GET /proof` — the daemon proves to the hook shim that it holds this run's
/// token before the shim sends it a hook body or the bearer token.
///
/// The request carries exactly one `X-RT-Challenge` of 64 lowercase hex (32
/// bytes); the answer is `204` with `x-rt-proof` set to
/// `HMAC-SHA256(hub.proof_key, challenge)` in lowercase hex and no body. A
/// missing, repeated or malformed challenge is `400`. Loopback router only.
pub(super) async fn proof_handler(State(hub): State<Hub>, headers: HeaderMap) -> Response {
    let mut values = headers.get_all("x-rt-challenge").iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return (StatusCode::BAD_REQUEST, "expected one X-RT-Challenge").into_response();
    };
    let Some(challenge) = value
        .to_str()
        .ok()
        .and_then(tracer_protocol::parse_lower_hex32)
    else {
        return (StatusCode::BAD_REQUEST, "malformed X-RT-Challenge").into_response();
    };
    let proof = tracer_protocol::daemon_proof(&hub.proof_key, &challenge);
    (
        StatusCode::NO_CONTENT,
        [("x-rt-proof", tracer_protocol::to_lower_hex(&proof))],
    )
        .into_response()
}

/// Logs under `status_trace` why a hook body was not applied.
fn log_unapplied(session_id: &str, reason: &'static str) {
    tracing::debug!(
        target: "status_trace",
        session = %session_id,
        reason,
        "hook dropped"
    );
}

/// The `X-RT-Hook-Time` header, nanoseconds since the Unix epoch.
fn hook_time(headers: &HeaderMap) -> Option<u128> {
    headers
        .get("x-rt-hook-time")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
}

/// The bearer token a request presents, when it uses the expected
/// `Authorization: Bearer <token>` form.
pub(super) fn presented_bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::pty_state;
    use crate::server::build_loopback_router;
    use crate::server::spawn::announce_replayed_prompt;
    use crate::server::test_support::{
        hook_request, idle_record, snapshot_of, test_hub, test_hub_with_attention,
    };
    use crate::session::ForkOrigin;
    use protocol::{AttentionReason, SessionMode, SessionStatus};
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt as _;

    /// A `MakeWriter` that keeps what a subscriber formats, for the
    /// `status_trace` tests.
    #[derive(Clone, Default)]
    struct LogCapture(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for LogCapture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .expect("the log buffer is not poisoned")
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl tracing_subscriber::fmt::MakeWriter<'_> for LogCapture {
        type Writer = Self;

        fn make_writer(&self) -> Self::Writer {
            self.clone()
        }
    }

    impl LogCapture {
        fn text(&self) -> String {
            let bytes = self.0.lock().expect("the log buffer is not poisoned");
            String::from_utf8_lossy(&bytes).into_owned()
        }
    }

    /// The subscriber a `status_trace` test captures with, filtered as the
    /// Detailed logging switch raises it.
    fn status_trace_subscriber(capture: LogCapture) -> impl tracing::Subscriber + Send + Sync {
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("status_trace=debug"))
            .with_ansi(false)
            .with_writer(capture)
            .finish()
    }

    #[tokio::test]
    async fn a_dropped_hook_logs_why() {
        let (hub, _scratch) = test_hub("hook-drop-trace");
        hub.sessions.insert(idle_record("s1"));
        let capture = LogCapture::default();
        let _guard = tracing::subscriber::set_default(status_trace_subscriber(capture.clone()));
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request(
                "s1",
                Some("wrong-token"),
                Some("100"),
                r#"{"hook_event_name":"Stop"}"#,
            ))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let text = capture.text();
        assert!(
            text.contains("hook dropped"),
            "the drop's cause line is missing: {text}"
        );
        assert!(text.contains("bad bearer token"), "{text}");
        assert!(text.contains("session=s1"), "{text}");
    }

    #[tokio::test]
    async fn hook_route_requires_a_bearer_token() {
        let (hub, _scratch) = test_hub("hook-auth");
        hub.sessions.insert(idle_record("s1"));
        let body = r#"{"hook_event_name":"UserPromptSubmit"}"#;
        for token in [None, Some("wrong-token")] {
            let response = build_loopback_router(hub.clone())
                .oneshot(hook_request("s1", token, Some("100"), body))
                .await
                .expect("router answers");
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{token:?}");
        }
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::Idle);
        assert_eq!(snapshot.pending_input, None);
    }

    #[tokio::test]
    async fn hook_route_accepts_an_unknown_session() {
        let (hub, _scratch) = test_hub("hook-unknown");
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request(
                "no-such-session",
                Some("test-token"),
                Some("100"),
                "{}",
            ))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn hook_route_drops_a_stale_event() {
        let (hub, _scratch) = test_hub("hook-stale");
        hub.sessions.insert(idle_record("s1"));
        let newer = r#"{"hook_event_name":"UserPromptSubmit"}"#;
        let older = r#"{"hook_event_name":"Stop"}"#;
        for (hook_time, body) in [("200", newer), ("100", older)] {
            let response = build_loopback_router(hub.clone())
                .oneshot(hook_request(
                    "s1",
                    Some("test-token"),
                    Some(hook_time),
                    body,
                ))
                .await
                .expect("router answers");
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }
        assert_eq!(snapshot_of(&hub, "s1").status, SessionStatus::Working);
    }

    #[tokio::test]
    async fn hook_route_applies_a_newer_event() {
        let (hub, _scratch) = test_hub("hook-apply");
        hub.sessions.insert(idle_record("s1"));
        let body = concat!(
            r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","#,
            r#""tool_input":{"questions":[{"question":"Which?","header":"Pick","#,
            r#""options":[{"label":"A"},{"label":"B"}],"multiSelect":false}]}}"#,
        );
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request("s1", Some("test-token"), Some("100"), body))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::AwaitingInput);
        assert_eq!(
            snapshot.pending_input,
            Some(protocol::PendingInput::Question {
                questions: vec![protocol::PendingQuestion {
                    question: "Which?".to_owned(),
                    header: "Pick".to_owned(),
                    options: vec!["A".to_owned(), "B".to_owned()],
                    option_descriptions: vec![String::new(), String::new()],
                    multi_select: false,
                    preview: false,
                }],
            })
        );
    }

    #[tokio::test]
    async fn hook_route_sends_a_live_line_to_the_sessions_channel() {
        let (hub, _scratch) = test_hub("hook-live-line");
        hub.sessions.insert(idle_record("s1"));
        let mut lines = hub.live_lines.subscribe("s1");
        let body = concat!(
            r#"{"hook_event_name":"MessageDisplay","prompt_id":"p1","message_id":"m1","#,
            r#""index":1,"final":true,"delta":"Yellow"}"#,
        );
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request("s1", Some("test-token"), Some("100"), body))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let line = lines.try_recv().expect("the route sent the live line").line;
        assert_eq!(
            line,
            agent_api::LiveLine {
                text: "Yellow".to_owned(),
                index: 1,
                message_key: Some("m1".to_owned()),
                prompt_key: Some("p1".to_owned()),
            }
        );
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::Idle);
        assert_eq!(snapshot.pending_input, None);
    }

    #[tokio::test]
    async fn hook_route_ignores_a_malformed_body() {
        let (hub, _scratch) = test_hub("hook-malformed");
        hub.sessions.insert(idle_record("s1"));
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request(
                "s1",
                Some("test-token"),
                Some("100"),
                "not json",
            ))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::Idle);
        assert_eq!(snapshot.pending_input, None);
    }

    #[tokio::test]
    async fn hook_route_unmapped_event_does_not_order() {
        let (hub, _scratch) = test_hub("hook-unmapped");
        hub.sessions.insert(idle_record("s1"));
        let unmapped = r#"{"hook_event_name":"Notification","notification_type":"something_else"}"#;
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request(
                "s1",
                Some("test-token"),
                Some("200"),
                unmapped,
            ))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let question = concat!(
            r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","#,
            r#""tool_input":{"questions":[]}}"#,
        );
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request(
                "s1",
                Some("test-token"),
                Some("100"),
                question,
            ))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(snapshot_of(&hub, "s1").status, SessionStatus::AwaitingInput);
    }

    #[tokio::test]
    async fn hook_route_drops_an_equal_time_event() {
        let (hub, _scratch) = test_hub("hook-equal-time");
        hub.sessions.insert(idle_record("s1"));
        let started = r#"{"hook_event_name":"UserPromptSubmit"}"#;
        let stop = r#"{"hook_event_name":"Stop"}"#;
        for body in [started, stop] {
            let response = build_loopback_router(hub.clone())
                .oneshot(hook_request("s1", Some("test-token"), Some("100"), body))
                .await
                .expect("router answers");
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }
        assert_eq!(snapshot_of(&hub, "s1").status, SessionStatus::Working);
    }

    #[tokio::test]
    async fn hook_route_drops_an_event_without_a_usable_time() {
        let (hub, _scratch) = test_hub("hook-no-time");
        hub.sessions.insert(idle_record("s1"));
        let body = r#"{"hook_event_name":"UserPromptSubmit"}"#;
        for hook_time in [None, Some("abc")] {
            let response = build_loopback_router(hub.clone())
                .oneshot(hook_request("s1", Some("test-token"), hook_time, body))
                .await
                .expect("router answers");
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::Idle);
        assert_eq!(snapshot.pending_input, None);
    }

    #[tokio::test]
    async fn hook_route_keeps_a_stopped_session_stopped() {
        let (hub, _scratch) = test_hub("hook-stopped");
        hub.sessions.insert(idle_record("s1"));
        hub.sessions
            .update("s1", |record| record.status = SessionStatus::Stopped);
        let body = r#"{"hook_event_name":"PostToolUse"}"#;
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request("s1", Some("test-token"), Some("100"), body))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::Stopped);
        assert_eq!(snapshot.pending_input, None);
    }

    /// One `Attention` per entry into `AwaitingInput`, on the real hook path:
    /// the question dialog the screen then shows raises no second event, past
    /// the hook's hold and a whole confirmation window, and an event for a
    /// session already waiting raises none.
    #[tokio::test(start_paused = true)]
    async fn hook_awaiting_input_raises_one_attention() {
        let (hub, _scratch, mut attention) = test_hub_with_attention("hook-attention");
        hub.sessions.insert(idle_record("s1"));
        let (output, output_rx) = tokio::sync::mpsc::unbounded_channel();
        let screen: crate::screen::SharedScreen =
            std::sync::Arc::new(std::sync::Mutex::new(crate::screen::Screen::new(140, 40)));
        pty_state::watch(
            &hub.sessions,
            "s1".to_owned(),
            pty_state::AgentStreams {
                output: output_rx,
                screen,
                rules: crate::screen::rules::rules_for(&agent_registry::default_agent()),
                chat: hub.chat_mirror.tap("s1", &agent_registry::default_agent()),
            },
            hub.attention_tx.clone(),
        );
        let question = concat!(
            r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","#,
            r#""tool_input":{"questions":[{"question":"Which?","header":"Pick","#,
            r#""options":[{"label":"A"},{"label":"B"}],"multiSelect":false}]}}"#,
        );
        let event: serde_json::Value = serde_json::from_str(question).expect("parse hook body");
        let signal = report(&event);
        crate::hook_status::apply_signal(&hub, "s1", Some(100), &signal, "Test");
        assert!(
            matches!(
                attention.try_recv().map(|event| event.reason),
                Ok(AttentionReason::AwaitingInput)
            ),
            "the hook transition raises attention"
        );
        // The `AskUserQuestion` dialog of `screen/fixtures/c31-ask-q1.txt`.
        let dialog = [
            "\x1b[H\x1b[2J  Which function should be added to calc.py next?",
            "",
            "  ❯ 1. sub",
            "    2. div",
            "",
            "  Enter to select · Tab/Arrow keys to navigate · Esc to cancel",
        ]
        .join("\r\n");
        for _ in 0..2 {
            output
                .send(dialog.clone().into_bytes())
                .expect("watcher still subscribed");
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
        }
        crate::hook_status::apply_signal(&hub, "s1", Some(200), &signal, "Test");
        assert!(
            attention.try_recv().is_err(),
            "the dialog on screen and a repeat event raise no second event"
        );
    }

    /// A hook event that arrives while its session is still being spawned —
    /// the tracer has started the child, but the record is not inserted yet —
    /// is held and applied at insertion, so a `SessionStart` or the kickoff
    /// prompt's `UserPromptSubmit` is not dropped on the unknown-session
    /// branch.
    #[tokio::test]
    async fn hook_before_the_insert_is_applied_after_it() {
        let (hub, _scratch) = test_hub("hook-before-insert");
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request(
                "s1",
                Some("test-token"),
                Some("100"),
                r#"{"hook_event_name":"UserPromptSubmit"}"#,
            ))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert!(
            hub.sessions.get("s1").is_none(),
            "the spawn has not inserted its record yet"
        );
        let (pending, _awaiting) = hub
            .pending_hooks
            .insert_with_pending(&hub, idle_record("s1"));
        pending.publish();
        assert_eq!(
            snapshot_of(&hub, "s1").status,
            SessionStatus::Working,
            "the kickoff prompt's hook survived the insert"
        );
        assert!(hook_driven_of(&hub, "s1"), "hooks now drive the session");
    }

    /// A buffered prompt followed by an event that clears it must not raise a
    /// stale "Needs you": the announcement follows the record's final state,
    /// not the number of events that passed through `AwaitingInput`.
    #[tokio::test]
    async fn a_cleared_buffered_prompt_raises_no_attention() {
        let (hub, _scratch, mut attention) = test_hub_with_attention("hook-replay-cleared");
        for (time, body) in [
            (
                100,
                r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash"}"#,
            ),
            (
                200,
                r#"{"hook_event_name":"PostToolUse","tool_name":"Bash"}"#,
            ),
            (300, r#"{"hook_event_name":"Stop"}"#),
        ] {
            let time = time.to_string();
            let response = build_loopback_router(hub.clone())
                .oneshot(hook_request(
                    "s1",
                    Some("test-token"),
                    Some(time.as_str()),
                    body,
                ))
                .await
                .expect("router answers");
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }
        let (pending, awaiting) = hub
            .pending_hooks
            .insert_with_pending(&hub, idle_record("s1"));
        pending.publish();
        announce_replayed_prompt(&hub, "s1", awaiting);
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(
            snapshot.status,
            SessionStatus::Idle,
            "the prompt was cleared, and the Stop ended the turn"
        );
        assert_eq!(snapshot.pending_input, None, "no prompt is pending");
        assert!(
            attention.try_recv().is_err(),
            "a prompt cleared during the replay raises no attention"
        );
    }

    /// A buffered prompt still held after the whole replay raises exactly one
    /// attention, naming `AwaitingInput`.
    #[tokio::test]
    async fn a_buffered_prompt_still_held_raises_one_attention() {
        let (hub, _scratch, mut attention) = test_hub_with_attention("hook-replay-held");
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request(
                "s1",
                Some("test-token"),
                Some("100"),
                r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash"}"#,
            ))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let (pending, awaiting) = hub
            .pending_hooks
            .insert_with_pending(&hub, idle_record("s1"));
        pending.publish();
        announce_replayed_prompt(&hub, "s1", awaiting);
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::AwaitingInput);
        assert!(
            snapshot.pending_input.is_some(),
            "the prompt is still pending"
        );
        assert!(
            matches!(
                attention.try_recv().map(|event| event.reason),
                Ok(AttentionReason::AwaitingInput)
            ),
            "the held prompt raises one attention"
        );
        assert!(attention.try_recv().is_err(), "exactly one attention");
    }

    /// A `GET /proof` carrying one `X-RT-Challenge` header per entry of
    /// `challenges`.
    fn proof_request(challenges: &[&str]) -> axum::http::Request<Body> {
        let mut builder = axum::http::Request::builder().method("GET").uri("/proof");
        for challenge in challenges {
            builder = builder.header("x-rt-challenge", *challenge);
        }
        builder.body(Body::empty()).expect("build proof request")
    }

    #[tokio::test]
    async fn proof_answers_a_valid_challenge() {
        let (hub, _scratch) = test_hub("proof-valid");
        let challenge = [0x5au8; 32];
        let response = build_loopback_router(hub.clone())
            .oneshot(proof_request(&[&tracer_protocol::to_lower_hex(&challenge)]))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let proofs: Vec<_> = response.headers().get_all("x-rt-proof").iter().collect();
        assert_eq!(proofs.len(), 1, "exactly one proof header");
        let expected = tracer_protocol::to_lower_hex(&tracer_protocol::daemon_proof(
            &hub.proof_key,
            &challenge,
        ));
        assert_eq!(proofs[0].to_str().expect("ascii proof"), expected);
        assert_eq!(
            hub.proof_key,
            tracer_protocol::daemon_proof_key(&hub.auth_token),
            "the key is derived from the run's token"
        );
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .expect("read body");
        assert!(body.is_empty(), "no body: {body:?}");
    }

    /// The daemon's real `/proof` answer, as hyper writes it on the wire,
    /// passes the shim's own head check and verifies.
    #[tokio::test]
    async fn the_real_proof_response_passes_the_shims_check() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        // A hang guard, never a must-beat bound: a passing run answers in
        // milliseconds.
        const GUARD: std::time::Duration = std::time::Duration::from_secs(120);
        let (hub, _scratch) = test_hub("proof-wire");
        let proof_key = hub.proof_key;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the loopback router");
        let addr = listener.local_addr().expect("listener addr");
        let server = tokio::spawn(axum::serve(listener, build_loopback_router(hub)).into_future());

        let challenge = [0xc3u8; 32];
        let mut stream = tokio::net::TcpStream::connect(addr)
            .await
            .expect("connect to the router");
        let request = format!(
            "GET /proof HTTP/1.1\r\nHost: {addr}\r\nX-RT-Challenge: {}\r\n\r\n",
            tracer_protocol::to_lower_hex(&challenge)
        );
        stream
            .write_all(request.as_bytes())
            .await
            .expect("write the proof request");
        let mut head = Vec::new();
        let read_head = async {
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                let read = stream.read(&mut byte).await.expect("read the answer");
                assert_ne!(read, 0, "the router closed before a full head");
                head.push(byte[0]);
            }
        };
        tokio::time::timeout(GUARD, read_head)
            .await
            .expect("the router answered");
        server.abort();

        let head = String::from_utf8(head).expect("a text head");
        let head = head
            .strip_suffix("\r\n\r\n")
            .expect("the head's blank line");
        let proof = tracer_protocol::parse_daemon_proof_head(head);
        assert!(
            proof.is_some(),
            "the shim's check refused the real head: {head:?}"
        );
        let proof = proof.expect("checked above");
        assert!(
            tracer_protocol::verify_daemon_proof(&proof_key, &challenge, &proof),
            "the proof verifies against the hub's key"
        );
    }

    #[tokio::test]
    async fn proof_refuses_a_missing_or_malformed_challenge() {
        let (hub, _scratch) = test_hub("proof-malformed");
        let valid = tracer_protocol::to_lower_hex(&[0x11u8; 32]);
        let upper = valid.to_ascii_uppercase().replace('1', "A");
        let short = &valid[..63];
        let cases: [&[&str]; 4] = [&[], &[upper.as_str()], &[short], &[&valid, &valid]];
        for challenges in cases {
            let response = build_loopback_router(hub.clone())
                .oneshot(proof_request(challenges))
                .await
                .expect("router answers");
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "challenges: {challenges:?}"
            );
            assert!(response.headers().get("x-rt-proof").is_none());
        }
    }

    #[tokio::test]
    async fn the_tailnet_router_has_no_proof_route() {
        use crate::server::remote::{build_tailnet_router, name_slot};
        let (hub, _scratch) = test_hub("proof-tailnet");
        let challenge = tracer_protocol::to_lower_hex(&[0x22u8; 32]);
        let response = build_tailnet_router(hub, name_slot(), 8787)
            .oneshot(proof_request(&[&challenge]))
            .await
            .expect("the router answers");
        assert!(
            matches!(
                response.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "status: {}",
            response.status()
        );
        assert!(response.headers().get("x-rt-proof").is_none());
    }

    /// Apply the hook `body` to `s1` at `event_time`, as the route does.
    fn apply_hook(hub: &Hub, body: &str, event_time: u128) {
        let event: serde_json::Value = serde_json::from_str(body).expect("parse hook body");
        crate::hook_status::apply_signal(hub, "s1", Some(event_time), &report(&event), "Test");
    }

    /// The report Claude's plugin maps `event` to, for a session with no
    /// spawn options.
    fn report(event: &serde_json::Value) -> agent_api::HookReport {
        agent_registry::plugin(&agent_registry::default_agent())
            .expect("Claude is registered")
            .map_hook_event(event, None)
            .expect("the body maps to a report")
    }

    /// Whether `id`'s record is driven by hook reports.
    fn hook_driven_of(hub: &Hub, id: &str) -> bool {
        let rec = hub.sessions.get(id).expect("session is in the registry");
        crate::sync::lock(&rec).hook_driven
    }

    /// The pending input `id`'s record holds.
    fn pending_input_of(hub: &Hub, id: &str) -> Option<protocol::PendingInput> {
        let rec = hub.sessions.get(id).expect("session is in the registry");
        crate::sync::lock(&rec).pending_input.clone()
    }

    /// A shell outlives the CLI whose hooks drive it: its `SessionEnd` hands
    /// the status back to the shell classifier, while an interactive session
    /// stays hook-driven.
    #[test]
    fn hook_status_clears_hook_driven_on_a_shell_session_end() {
        let (hub, _scratch) = test_hub("hook-session-end");
        let mut shell = idle_record("shell");
        shell.mode = SessionMode::PlainShell;
        hub.sessions.insert(shell);
        hub.sessions.insert(idle_record("agent"));
        let apply = |id: &str, body: &str, event_time: u128| {
            let event: serde_json::Value = serde_json::from_str(body).expect("parse hook body");
            crate::hook_status::apply_signal(&hub, id, Some(event_time), &report(&event), "Test");
        };

        for id in ["shell", "agent"] {
            apply(id, r#"{"hook_event_name":"UserPromptSubmit"}"#, 100);
            apply(
                id,
                r#"{"hook_event_name":"Elicitation","mcp_server_name":"MCP","message":"pick"}"#,
                150,
            );
            assert!(hook_driven_of(&hub, id), "{id} is driven by its hooks");
            assert!(
                pending_input_of(&hub, id).is_some(),
                "{id} waits on its prompt"
            );
        }

        let end = r#"{"hook_event_name":"SessionEnd","reason":"prompt_input_exit"}"#;
        apply("shell", end, 200);
        apply("agent", end, 200);
        assert!(
            !hook_driven_of(&hub, "shell"),
            "the shell falls back to its classifier once its CLI ends"
        );
        assert!(
            pending_input_of(&hub, "shell").is_none(),
            "the end clears the shell's pending prompt"
        );
        assert!(
            hook_driven_of(&hub, "agent"),
            "the agent session stays hook-driven"
        );
    }

    /// `id`'s conversation id, read under its record lock.
    fn conversation_id_of(hub: &Hub, id: &str) -> Option<String> {
        let rec = hub.sessions.get(id).expect("session is in the registry");
        crate::sync::lock(&rec).conversation_id.clone()
    }

    /// The last assistant message `id`'s record holds.
    fn last_message_of(hub: &Hub, id: &str) -> Option<String> {
        let rec = hub.sessions.get(id).expect("session is in the registry");
        crate::sync::lock(&rec).last_assistant_message.clone()
    }

    /// The newest recent action on `id`'s record.
    fn last_action_of(hub: &Hub, id: &str) -> Option<String> {
        let rec = hub.sessions.get(id).expect("session is in the registry");
        crate::sync::lock(&rec).recent_actions.last().cloned()
    }

    /// A `SessionStart` for a `/clear` carries a new conversation id, and the
    /// record moves to it.
    #[tokio::test]
    async fn hook_session_start_clear_updates_the_conversation_id() {
        let (hub, _scratch) = test_hub("hook-session-start-clear");
        hub.sessions.insert(idle_record("s1"));
        hub.sessions.update("s1", |rec| {
            rec.conversation_id = Some("old-conv".to_owned());
        });
        apply_hook(
            &hub,
            r#"{"hook_event_name":"SessionStart","source":"clear","session_id":"new-conv"}"#,
            100,
        );
        assert_eq!(
            conversation_id_of(&hub, "s1").as_deref(),
            Some("new-conv"),
            "a clear moves the session to its new conversation"
        );
    }

    /// A resumed session reports the id it already had, so the write is a
    /// no-op.
    #[tokio::test]
    async fn hook_session_start_resume_with_the_same_id_leaves_it() {
        let (hub, _scratch) = test_hub("hook-session-start-resume-same");
        hub.sessions.insert(idle_record("s1"));
        hub.sessions.update("s1", |rec| {
            rec.conversation_id = Some("same-conv".to_owned());
        });
        apply_hook(
            &hub,
            r#"{"hook_event_name":"SessionStart","source":"resume","session_id":"same-conv"}"#,
            100,
        );
        assert_eq!(
            conversation_id_of(&hub, "s1").as_deref(),
            Some("same-conv"),
            "a resume keeps the conversation it resumed"
        );
    }

    /// There is no source gate: a `resume` that reports a different id moves
    /// the record like any other `SessionStart`.
    #[tokio::test]
    async fn hook_session_start_resume_with_a_new_id_updates_it() {
        let (hub, _scratch) = test_hub("hook-session-start-resume-new");
        hub.sessions.insert(idle_record("s1"));
        hub.sessions.update("s1", |rec| {
            rec.conversation_id = Some("old-conv".to_owned());
        });
        apply_hook(
            &hub,
            r#"{"hook_event_name":"SessionStart","source":"resume","session_id":"new-conv"}"#,
            100,
        );
        assert_eq!(
            conversation_id_of(&hub, "s1").as_deref(),
            Some("new-conv"),
            "the source does not gate the id write"
        );
    }

    /// `Stop` keeps the message the turn ended with; a later `Stop` with no
    /// message keeps it.
    #[tokio::test]
    async fn hook_stop_stores_the_last_message() {
        let (hub, _scratch) = test_hub("hook-stop-message");
        hub.sessions.insert(idle_record("s1"));
        apply_hook(
            &hub,
            r#"{"hook_event_name":"Stop","last_assistant_message":"All done."}"#,
            100,
        );
        assert_eq!(
            last_message_of(&hub, "s1").as_deref(),
            Some("All done."),
            "a stop stores the message it ended with"
        );
        apply_hook(&hub, r#"{"hook_event_name":"Stop"}"#, 200);
        assert_eq!(
            last_message_of(&hub, "s1").as_deref(),
            Some("All done."),
            "an absent message keeps the previous one"
        );
        apply_hook(
            &hub,
            r#"{"hook_event_name":"Stop","last_assistant_message":""}"#,
            300,
        );
        assert_eq!(
            last_message_of(&hub, "s1").as_deref(),
            Some("All done."),
            "an empty message keeps the previous one too"
        );
    }

    /// `StopFailure` leaves a recent-actions line, naming the reason when the
    /// payload carries one.
    #[tokio::test]
    async fn hook_stop_failure_adds_a_recent_action() {
        let (hub, _scratch) = test_hub("hook-stop-failure");
        hub.sessions.insert(idle_record("s1"));
        apply_hook(
            &hub,
            r#"{"hook_event_name":"StopFailure","reason":"overloaded"}"#,
            100,
        );
        assert_eq!(
            last_action_of(&hub, "s1").as_deref(),
            Some("stop failed: overloaded"),
            "the newest action names the failure"
        );
        apply_hook(&hub, r#"{"hook_event_name":"StopFailure"}"#, 200);
        assert_eq!(
            last_action_of(&hub, "s1").as_deref(),
            Some("stop failed"),
            "a failure with no reason leaves the bare line"
        );
    }

    /// A `/clear`'s new id reaches the sidecar through the registry's mirror,
    /// so a reattach or daemon restart keeps it.
    #[tokio::test]
    async fn hook_session_start_clear_reaches_the_sidecar() {
        use crate::history::test_support::write_meta_for;
        let (hub, _scratch) = test_hub("hook-sidecar-id");
        write_meta_for(&hub.dirs, "s1");
        hub.sessions.insert(idle_record("s1"));
        // Bring the sidecar in line with the record first, so the id is the
        // only mirrored field that differs when the hook lands.
        hub.sessions.update("s1", |_| {});
        apply_hook(
            &hub,
            r#"{"hook_event_name":"SessionStart","source":"clear","session_id":"new-conv"}"#,
            100,
        );
        let meta = crate::orphan::load_meta(&hub.dirs, "s1").expect("load meta");
        assert_eq!(
            meta.conversation_id.as_deref(),
            Some("new-conv"),
            "the hook's id is mirrored into the sidecar"
        );
    }

    /// A terminal session takes no detail write: a late `/clear` event
    /// changes neither its id nor its last message.
    #[tokio::test]
    async fn hook_session_start_clear_for_a_terminal_session_changes_nothing() {
        let (hub, _scratch) = test_hub("hook-terminal-guard");
        hub.sessions.insert(idle_record("s1"));
        hub.sessions.update("s1", |rec| {
            rec.status = SessionStatus::Stopped;
            rec.conversation_id = Some("old-conv".to_owned());
            rec.last_assistant_message = Some("kept".to_owned());
        });
        apply_hook(
            &hub,
            r#"{"hook_event_name":"SessionStart","source":"clear","session_id":"new-conv"}"#,
            100,
        );
        assert_eq!(
            conversation_id_of(&hub, "s1").as_deref(),
            Some("old-conv"),
            "a terminal session keeps its id"
        );
        assert_eq!(
            last_message_of(&hub, "s1").as_deref(),
            Some("kept"),
            "a terminal session keeps its message"
        );
    }

    /// An event at or before the last applied time is dropped whole: it
    /// changes neither the id nor the message.
    #[tokio::test]
    async fn hook_a_stale_event_changes_nothing() {
        let (hub, _scratch) = test_hub("hook-stale-event");
        hub.sessions.insert(idle_record("s1"));
        hub.sessions.update("s1", |rec| {
            rec.last_hook_time = Some(100);
            rec.conversation_id = Some("old-conv".to_owned());
            rec.last_assistant_message = Some("kept".to_owned());
        });
        apply_hook(
            &hub,
            r#"{"hook_event_name":"SessionStart","source":"clear","session_id":"new-conv"}"#,
            100,
        );
        apply_hook(
            &hub,
            r#"{"hook_event_name":"Stop","last_assistant_message":"stale"}"#,
            99,
        );
        assert_eq!(
            conversation_id_of(&hub, "s1").as_deref(),
            Some("old-conv"),
            "a stale start changes no id"
        );
        assert_eq!(
            last_message_of(&hub, "s1").as_deref(),
            Some("kept"),
            "a stale stop changes no message"
        );
    }

    /// The id later becomes `claude --resume <id>` and a transcript path, so
    /// a value that is not plain is refused.
    #[tokio::test]
    async fn hook_session_start_refuses_a_non_plain_id() {
        let (hub, _scratch) = test_hub("hook-plain-id");
        hub.sessions.insert(idle_record("s1"));
        hub.sessions.update("s1", |rec| {
            rec.conversation_id = Some("old-conv".to_owned());
        });
        for (index, id) in ["../x", r"C:\conversations\x", "a/b"].iter().enumerate() {
            let body = serde_json::json!({
                "hook_event_name": "SessionStart",
                "source": "clear",
                "session_id": id,
            })
            .to_string();
            apply_hook(&hub, &body, 100 + index as u128);
            assert_eq!(
                conversation_id_of(&hub, "s1").as_deref(),
                Some("old-conv"),
                "{id} is refused"
            );
        }
    }

    /// A session with no id at all may gain one from a `/clear`.
    #[tokio::test]
    async fn hook_session_start_clear_sets_a_missing_id() {
        let (hub, _scratch) = test_hub("hook-missing-id");
        hub.sessions.insert(idle_record("s1"));
        apply_hook(
            &hub,
            r#"{"hook_event_name":"SessionStart","source":"clear","session_id":"fresh-conv"}"#,
            100,
        );
        assert_eq!(
            conversation_id_of(&hub, "s1").as_deref(),
            Some("fresh-conv"),
            "a missing id is filled in"
        );
    }

    /// The message is capped in bytes, so a multi-byte message over 8 KiB
    /// cannot grow past it and is cut with the ellipsis.
    #[tokio::test]
    async fn hook_stop_caps_the_message_at_eight_kib() {
        let (hub, _scratch) = test_hub("hook-stop-cap");
        hub.sessions.insert(idle_record("s1"));
        let body = serde_json::json!({
            "hook_event_name": "Stop",
            "last_assistant_message": "é".repeat(5000),
        })
        .to_string();
        apply_hook(&hub, &body, 100);
        let stored = last_message_of(&hub, "s1").expect("a message is stored");
        assert!(stored.len() <= 8 * 1024, "{} bytes", stored.len());
        assert!(stored.ends_with('…'), "the cut ends in the ellipsis");
    }

    /// A hook POST from the user-layer shim: `hook_request` plus its
    /// `X-RT-Hook-Source: user` header.
    fn user_hook_request(session: &str, hook_time: &str, body: &str) -> axum::http::Request<Body> {
        let mut request = hook_request(session, Some("test-token"), Some(hook_time), body);
        request.headers_mut().insert(
            "x-rt-hook-source",
            axum::http::HeaderValue::from_static("user"),
        );
        request
    }

    /// An idle plain shell `id` that no screen or spawn has promoted.
    fn unpromoted_shell(id: &str) -> crate::session::SessionRecord {
        let mut shell = idle_record(id);
        shell.mode = SessionMode::PlainShell;
        shell.program_name = Some("pwsh".to_owned());
        shell
    }

    /// `id`'s promotion fields: `agent_in_shell`, `hook_agent`,
    /// `hook_driven` and `conversation_id`.
    fn promotion_of(
        hub: &Hub,
        id: &str,
    ) -> (bool, Option<protocol::AgentId>, bool, Option<String>) {
        let rec = hub.sessions.get(id).expect("session is in the registry");
        let rec = crate::sync::lock(&rec);
        (
            rec.agent_in_shell,
            rec.hook_agent.clone(),
            rec.hook_driven,
            rec.conversation_id.clone(),
        )
    }

    const STARTUP: &str =
        r#"{"hook_event_name":"SessionStart","source":"startup","session_id":"conv-user"}"#;

    #[tokio::test]
    async fn user_source_session_start_promotes_an_unpromoted_plain_shell() {
        let (hub, _scratch) = test_hub("hook-user-promote");
        hub.sessions.insert(unpromoted_shell("s1"));
        let response = build_loopback_router(hub.clone())
            .oneshot(user_hook_request("s1", "100", STARTUP))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            promotion_of(&hub, "s1"),
            (
                true,
                Some(agent_registry::default_agent()),
                true,
                Some("conv-user".to_owned())
            ),
            "the shell is promoted and its hooks map at once"
        );
        assert!(
            hub.sessions.discovery().waiter("s1").is_none(),
            "the hook path starts no discovery waiter"
        );
    }

    #[tokio::test]
    async fn user_source_other_event_on_an_unpromoted_plain_shell_is_dropped() {
        let (hub, _scratch) = test_hub("hook-user-other");
        hub.sessions.insert(unpromoted_shell("s1"));
        let response = build_loopback_router(hub.clone())
            .oneshot(user_hook_request(
                "s1",
                "100",
                r#"{"hook_event_name":"UserPromptSubmit"}"#,
            ))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(promotion_of(&hub, "s1"), (false, None, false, None));
        assert_eq!(snapshot_of(&hub, "s1").status, SessionStatus::Idle);
    }

    #[tokio::test]
    async fn injected_session_start_does_not_promote_a_plain_shell() {
        let (hub, _scratch) = test_hub("hook-injected-no-promote");
        hub.sessions.insert(unpromoted_shell("s1"));
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request("s1", Some("test-token"), Some("100"), STARTUP))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(promotion_of(&hub, "s1"), (false, None, false, None));
    }

    /// Send `body` to `s1` from the user-layer shim at `hook_time`.
    async fn send_user(hub: &Hub, hook_time: &str, body: &str) {
        let response = build_loopback_router(hub.clone())
            .oneshot(user_hook_request("s1", hook_time, body))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    /// A user-layer `SessionStart` for conversation `id`.
    fn user_start(id: &str) -> String {
        user_start_from(id, "startup")
    }

    /// A user-layer `SessionStart` for conversation `id`, started from `source`.
    fn user_start_from(id: &str, source: &str) -> String {
        serde_json::json!({
            "hook_event_name": "SessionStart",
            "source": source,
            "session_id": id,
        })
        .to_string()
    }

    /// A user-layer `SessionEnd` for conversation `id`.
    fn user_end(id: &str) -> String {
        user_end_of(id, "prompt_input_exit")
    }

    /// A user-layer `SessionEnd` for conversation `id`, ended for `reason`.
    fn user_end_of(id: &str, reason: &str) -> String {
        serde_json::json!({
            "hook_event_name": "SessionEnd",
            "reason": reason,
            "session_id": id,
        })
        .to_string()
    }

    /// A user-layer `UserPromptSubmit` from conversation `id`.
    fn user_prompt_of(id: &str) -> String {
        serde_json::json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": id,
        })
        .to_string()
    }

    #[tokio::test]
    async fn user_source_event_from_a_nested_conversation_is_dropped() {
        let (hub, _scratch) = test_hub("hook-user-nested");
        hub.sessions.insert(unpromoted_shell("s1"));
        send_user(&hub, "100", &user_start("conv-a")).await;
        // An agent the shell's agent ran inherits the session's variables.
        send_user(&hub, "200", &user_start("conv-b")).await;
        send_user(&hub, "300", &user_end("conv-b")).await;
        let rec = hub.sessions.get("s1").expect("session is in the registry");
        let rec = crate::sync::lock(&rec);
        assert_eq!(rec.conversation_id.as_deref(), Some("conv-a"));
        assert!(rec.hook_driven, "the pinned run still drives the shell");
        assert!(rec.agent_in_shell, "the shell stays promoted");
        assert!(
            !rec.agent_exit_announced,
            "the nested end did not end the shell's run"
        );
    }

    #[tokio::test]
    async fn user_source_session_start_after_the_pinned_run_ended_pins_again() {
        let (hub, _scratch) = test_hub("hook-user-repin");
        hub.sessions.insert(unpromoted_shell("s1"));
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_end("conv-a")).await;
        assert!(!hook_driven_of(&hub, "s1"), "the pinned run ended");
        send_user(&hub, "300", &user_start("conv-b")).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("conv-b"));
        assert!(hook_driven_of(&hub, "s1"), "the new run drives the shell");
    }

    /// A `/clear` ends one conversation and starts the next under the same
    /// run, so the start that follows it moves the pin instead of being
    /// dropped as another conversation's.
    #[tokio::test]
    async fn a_clear_session_start_moves_the_pin_to_its_new_conversation() {
        let (hub, _scratch) = test_hub("hook-user-clear-repin");
        hub.sessions.insert(unpromoted_shell("s1"));
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_end_of("conv-a", "clear")).await;
        assert!(hook_driven_of(&hub, "s1"), "a /clear keeps the run");
        send_user(&hub, "300", &user_start_from("conv-b", "clear")).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("conv-b"));
        assert!(
            hook_driven_of(&hub, "s1"),
            "the cleared run drives the shell"
        );
        send_user(&hub, "400", &user_prompt_of("conv-b")).await;
        assert_eq!(
            snapshot_of(&hub, "s1").status,
            SessionStatus::Working,
            "an event of the new conversation still applies"
        );
    }

    /// A `/resume` swaps the conversation under the same run: its start moves
    /// the pin too.
    #[tokio::test]
    async fn a_resume_session_start_moves_the_pin_to_its_new_conversation() {
        let (hub, _scratch) = test_hub("hook-user-resume-repin");
        hub.sessions.insert(unpromoted_shell("s1"));
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_end_of("conv-a", "resume")).await;
        assert!(hook_driven_of(&hub, "s1"), "a /resume keeps the run");
        send_user(&hub, "300", &user_start_from("conv-b", "resume")).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("conv-b"));
        assert!(
            hook_driven_of(&hub, "s1"),
            "the resumed run drives the shell"
        );
        send_user(&hub, "400", &user_prompt_of("conv-b")).await;
        assert_eq!(
            snapshot_of(&hub, "s1").status,
            SessionStatus::Working,
            "an event of the new conversation still applies"
        );
    }

    /// A nested `claude --resume` launch starts with source `resume` too, and
    /// posts user-source events with the shell's own session variables: with
    /// no end of the pinned conversation before it, its start is dropped.
    #[tokio::test]
    async fn a_nested_resume_launch_does_not_take_the_pin() {
        let (hub, _scratch) = test_hub("hook-user-nested-resume");
        hub.sessions.insert(unpromoted_shell("s1"));
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_start_from("x", "resume")).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("conv-a"));
        assert!(
            hook_driven_of(&hub, "s1"),
            "the pinned run drives the shell"
        );
        send_user(&hub, "300", &user_prompt_of("conv-a")).await;
        assert_eq!(
            snapshot_of(&hub, "s1").status,
            SessionStatus::Working,
            "an event of the pinned conversation still applies"
        );
    }

    /// `/branch` starts its new conversation with source `fork` after the
    /// pinned conversation's `resume` end: its start takes the pin.
    #[tokio::test]
    async fn a_branch_moves_the_pin_to_its_fork() {
        let (hub, _scratch) = test_hub("hook-user-branch-fork");
        hub.sessions.insert(unpromoted_shell("s1"));
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_end_of("conv-a", "resume")).await;
        assert!(hook_driven_of(&hub, "s1"), "a /branch keeps the run");
        send_user(&hub, "300", &user_start_from("b", "fork")).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("b"));
        assert!(hook_driven_of(&hub, "s1"), "the branch drives the shell");
        send_user(&hub, "400", &user_prompt_of("b")).await;
        assert_eq!(
            snapshot_of(&hub, "s1").status,
            SessionStatus::Working,
            "an event of the branch applies"
        );
    }

    /// The hand-off one start spends is gone for the next: a start with no
    /// end of the pinned conversation before it is dropped.
    #[tokio::test]
    async fn a_handoff_is_spent_by_the_next_start() {
        let (hub, _scratch) = test_hub("hook-user-handoff-spent");
        hub.sessions.insert(unpromoted_shell("s1"));
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_end_of("conv-a", "clear")).await;
        send_user(&hub, "300", &user_start_from("n", "clear")).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("n"));
        send_user(&hub, "400", &user_start_from("x", "resume")).await;
        assert_eq!(
            conversation_id_of(&hub, "s1").as_deref(),
            Some("n"),
            "a second start with no end before it is dropped"
        );
        send_user(&hub, "500", &user_prompt_of("n")).await;
        assert_eq!(
            snapshot_of(&hub, "s1").status,
            SessionStatus::Working,
            "an event of the pinned conversation applies"
        );
    }

    /// A nested run's own end names another conversation, so it arms no
    /// hand-off for its start.
    #[tokio::test]
    async fn a_nested_runs_session_end_does_not_arm_the_handoff() {
        let (hub, _scratch) = test_hub("hook-user-nested-end-no-handoff");
        hub.sessions.insert(unpromoted_shell("s1"));
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_end_of("x", "resume")).await;
        send_user(&hub, "300", &user_start_from("x", "resume")).await;
        assert_eq!(
            conversation_id_of(&hub, "s1").as_deref(),
            Some("conv-a"),
            "a nested run's end arms nothing"
        );
        assert!(
            hook_driven_of(&hub, "s1"),
            "the pinned run drives the shell"
        );
    }

    #[tokio::test]
    async fn user_source_session_start_without_a_hook_time_does_not_promote() {
        let (hub, _scratch) = test_hub("hook-user-no-time");
        hub.sessions.insert(unpromoted_shell("s1"));
        let mut request = hook_request("s1", Some("test-token"), None, STARTUP);
        request.headers_mut().insert(
            "x-rt-hook-source",
            axum::http::HeaderValue::from_static("user"),
        );
        let response = build_loopback_router(hub.clone())
            .oneshot(request)
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(promotion_of(&hub, "s1"), (false, None, false, None));
    }

    /// `id`'s shell label, read under its record lock.
    fn shell_label_of(hub: &Hub, id: &str) -> Option<String> {
        let rec = hub.sessions.get(id).expect("session is in the registry");
        crate::sync::lock(&rec).shell_label.clone()
    }

    /// Insert `record` with every event held for it replayed, and publish it.
    fn insert_held(hub: &Hub, record: crate::session::SessionRecord) {
        let (pending, _awaiting) = hub.pending_hooks.insert_with_pending(hub, record);
        pending.publish();
    }

    const PROMPT: &str = r#"{"hook_event_name":"UserPromptSubmit"}"#;

    /// The promotion fields of a shell promoted by the user-layer `STARTUP`.
    fn promoted_by_startup() -> (bool, Option<protocol::AgentId>, bool, Option<String>) {
        (
            true,
            Some(agent_registry::default_agent()),
            true,
            Some("conv-user".to_owned()),
        )
    }

    #[tokio::test]
    async fn held_user_session_start_promotes_an_unpromoted_plain_shell() {
        let (hub, _scratch) = test_hub("hook-held-user-promote");
        send_user(&hub, "100", STARTUP).await;
        send_user(&hub, "200", PROMPT).await;
        assert!(hub.sessions.get("s1").is_none(), "both events were held");
        insert_held(&hub, unpromoted_shell("s1"));
        assert_eq!(
            promotion_of(&hub, "s1"),
            promoted_by_startup(),
            "the held start promoted the shell, as it would live"
        );
        assert_eq!(
            snapshot_of(&hub, "s1").status,
            SessionStatus::Working,
            "the held prompt mapped once the shell was promoted"
        );
        assert_eq!(shell_label_of(&hub, "s1").as_deref(), Some("pwsh"));
        assert!(
            hub.sessions.discovery().waiter("s1").is_none(),
            "the replay starts no discovery waiter"
        );
    }

    #[tokio::test]
    async fn held_user_event_before_its_session_start_is_dropped_as_live() {
        let (hub, _scratch) = test_hub("hook-held-user-order");
        send_user(&hub, "150", PROMPT).await;
        send_user(&hub, "100", STARTUP).await;
        insert_held(&hub, unpromoted_shell("s1"));
        assert_eq!(promotion_of(&hub, "s1"), promoted_by_startup());
        assert_eq!(
            snapshot_of(&hub, "s1").status,
            SessionStatus::Idle,
            "the prompt held before the start mapped to nothing, as live"
        );
    }

    #[tokio::test]
    async fn held_user_other_event_on_an_unpromoted_shell_maps_nothing() {
        let (hub, _scratch) = test_hub("hook-held-user-other");
        send_user(&hub, "100", PROMPT).await;
        insert_held(&hub, unpromoted_shell("s1"));
        assert_eq!(promotion_of(&hub, "s1"), (false, None, false, None));
        assert_eq!(snapshot_of(&hub, "s1").status, SessionStatus::Idle);
    }

    #[tokio::test]
    async fn held_injected_session_start_does_not_promote_a_plain_shell() {
        let (hub, _scratch) = test_hub("hook-held-injected");
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request("s1", Some("test-token"), Some("100"), STARTUP))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        insert_held(&hub, unpromoted_shell("s1"));
        assert_eq!(promotion_of(&hub, "s1"), (false, None, false, None));
    }

    #[tokio::test]
    async fn held_user_session_start_without_a_hook_time_does_not_promote() {
        let (hub, _scratch) = test_hub("hook-held-user-no-time");
        let mut request = hook_request("s1", Some("test-token"), None, STARTUP);
        request.headers_mut().insert(
            "x-rt-hook-source",
            axum::http::HeaderValue::from_static("user"),
        );
        let response = build_loopback_router(hub.clone())
            .oneshot(request)
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        insert_held(&hub, unpromoted_shell("s1"));
        assert_eq!(promotion_of(&hub, "s1"), (false, None, false, None));
    }

    #[tokio::test]
    async fn held_user_event_from_a_nested_conversation_is_dropped() {
        let (hub, _scratch) = test_hub("hook-held-user-nested");
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_start("conv-b")).await;
        send_user(&hub, "300", &user_end("conv-b")).await;
        insert_held(&hub, unpromoted_shell("s1"));
        let rec = hub.sessions.get("s1").expect("session is in the registry");
        let rec = crate::sync::lock(&rec);
        assert_eq!(rec.conversation_id.as_deref(), Some("conv-a"));
        assert!(rec.hook_driven, "the pinned run still drives the shell");
        assert!(rec.agent_in_shell, "the shell is promoted");
        assert!(
            !rec.agent_exit_announced,
            "the nested end did not end the shell's run"
        );
    }

    #[tokio::test]
    async fn held_user_run_ended_then_live_session_start_pins_again() {
        let (hub, _scratch) = test_hub("hook-held-user-repin");
        let mut events = hub.sessions.subscribe();
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_end("conv-a")).await;
        insert_held(&hub, unpromoted_shell("s1"));
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("conv-a"));
        assert!(!hook_driven_of(&hub, "s1"), "the held run ended");
        send_user(&hub, "300", &user_start("conv-b")).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("conv-b"));
        assert!(hook_driven_of(&hub, "s1"), "the new run drives the shell");
        while let Ok(event) = events.try_recv() {
            assert!(
                !matches!(event, crate::session::SessionEvent::AgentExited { .. }),
                "the held end is not announced"
            );
        }
    }

    #[tokio::test]
    async fn a_held_branch_start_after_the_pinned_end_moves_the_pin() {
        let (hub, _scratch) = test_hub("hook-held-user-branch-pin");
        send_user(&hub, "100", &user_start("conv-a")).await;
        send_user(&hub, "200", &user_end_of("conv-a", "resume")).await;
        send_user(&hub, "300", &user_start_from("b", "fork")).await;
        insert_held(&hub, unpromoted_shell("s1"));
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("b"));
        assert!(hook_driven_of(&hub, "s1"), "the branch drives the shell");
    }

    #[tokio::test]
    async fn live_user_hook_after_the_replay_sees_one_promotion() {
        let (hub, _scratch) = test_hub("hook-held-then-live");
        send_user(&hub, "100", &user_start("conv-a")).await;
        let (pending, _awaiting) = hub
            .pending_hooks
            .insert_with_pending(&hub, unpromoted_shell("s1"));
        send_user(&hub, "200", PROMPT).await;
        send_user(&hub, "50", &user_start("conv-x")).await;
        pending.publish();
        assert_eq!(
            snapshot_of(&hub, "s1").status,
            SessionStatus::Working,
            "the live prompt mapped on the shell the replay promoted"
        );
        assert_eq!(
            shell_label_of(&hub, "s1").as_deref(),
            Some("pwsh"),
            "the shell was promoted once"
        );
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some("conv-a"));
    }

    #[tokio::test]
    async fn a_user_hook_deferred_after_the_insert_runs_the_user_rules() {
        let (hub, _scratch) = test_hub("hook-user-defer-race");
        // The handler missed the record, then the spawn inserted it before
        // the event was held.
        hub.sessions.insert(unpromoted_shell("s1"));
        let body: serde_json::Value = serde_json::from_str(STARTUP).expect("parse hook body");
        hub.pending_hooks.defer(
            &hub,
            "s1",
            crate::hook_status::HookHeaders::user(Some(100)),
            body,
            STARTUP.len(),
        );
        assert_eq!(promotion_of(&hub, "s1"), promoted_by_startup());
    }

    #[tokio::test]
    async fn a_replayed_promotion_leaves_the_screen_nothing_to_discover() {
        let (hub, _scratch) = test_hub("hook-held-then-screen");
        send_user(&hub, "100", STARTUP).await;
        send_user(&hub, "200", PROMPT).await;
        insert_held(&hub, unpromoted_shell("s1"));
        assert_eq!(
            pty_state::promote_plain_shell(&hub.sessions, "s1"),
            crate::session::ShownAgent::Redetected,
            "the screen sees the agent the replay promoted"
        );
        crate::conversations::discovery::watch_promoted_shell(
            &hub.sessions,
            "s1",
            chrono::Utc::now(),
            None,
        );
        assert!(
            hub.sessions.discovery().waiter("s1").is_none(),
            "the shell holds the hook's conversation, so nothing is looked for"
        );
    }

    /// Backgrounding a session starts an idle spare beside the forked copy,
    /// under the same injected hooks. Its `startup` can come last, and the
    /// record must stay on the conversation the user is in. A `startup` with
    /// no job folder is a Claude started by hand, whose id is taken.
    #[tokio::test]
    async fn a_background_spares_session_start_keeps_the_conversation_id() {
        const COPY: &str = "8a76770f-d515-450c-ae35-3e5087925cb6";
        const SPARE: &str = "8f7625ea-7465-43d7-9551-909b1de5ab0c";
        const BY_HAND: &str = "f2064264-26a3-4cf4-9d3c-0d6b0a1f7f10";
        let (hub, scratch) = test_hub("hook-background-spare");
        let home = scratch.path().join("claude-home");
        for id in [COPY, SPARE] {
            std::fs::create_dir_all(home.join("jobs").join(&id[..8]).join("tmp"))
                .expect("create the job folder");
        }
        std::fs::write(home.join("jobs").join(&COPY[..8]).join("state.json"), "{}")
            .expect("write the copy's state");
        hub.sessions.insert(idle_record("s1"));
        let start = async |time: &str, source: &str, id: &str| {
            let transcript = home
                .join("projects")
                .join("proj")
                .join(format!("{id}.jsonl"));
            let body = serde_json::json!({ "hook_event_name": "SessionStart", "source": source, "session_id": id, "transcript_path": transcript }).to_string();
            let response = build_loopback_router(hub.clone())
                .oneshot(hook_request("s1", Some("test-token"), Some(time), &body))
                .await
                .expect("router answers");
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            conversation_id_of(&hub, "s1")
        };
        assert_eq!(start("100", "fork", COPY).await.as_deref(), Some(COPY));
        assert_eq!(
            start("200", "startup", SPARE).await.as_deref(),
            Some(COPY),
            "an idle spare is not the conversation on screen"
        );
        assert_eq!(
            start("300", "startup", BY_HAND).await.as_deref(),
            Some(BY_HAND),
            "a Claude started by hand in the shell is"
        );
    }

    /// A fork copy's `SessionStart` moves the record to the copy and keeps the
    /// conversation it forked from, keyed to the copy. A spare's or a same-id
    /// start leaves it, a second fork chains it, and a Claude started by hand
    /// clears it.
    #[tokio::test]
    async fn a_fork_start_records_the_conversation_it_forked_from() {
        const ORIGINAL: &str = "0c1d2e3f-4a5b-4c6d-8e7f-901a2b3c4d5e";
        const COPY2: &str = "5b6c7d8e-9f0a-4b1c-8d2e-3f4a5b6c7d8e";
        const BY_HAND: &str = "f2064264-26a3-4cf4-9d3c-0d6b0a1f7f10";
        let (hub, scratch) = test_hub("hook-fork-origin");
        let home = scratch.path().join("claude-home");
        let mut rec = idle_record("s1");
        rec.conversation_id = Some(ORIGINAL.to_owned());
        hub.sessions.insert(rec);
        let origin = |copy: &str, earlier: &[&str]| {
            Some(ForkOrigin {
                copy: copy.to_owned(),
                earlier: earlier.iter().map(|id| (*id).to_owned()).collect(),
            })
        };

        send_injected(&hub, "100", &background_start(&home, "fork", COPY)).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some(COPY));
        assert_eq!(fork_origin_of(&hub, "s1"), origin(COPY, &[ORIGINAL]));
        send_injected(&hub, "200", &background_start(&home, "startup", SPARE)).await;
        assert_eq!(
            fork_origin_of(&hub, "s1"),
            origin(COPY, &[ORIGINAL]),
            "a spare's start changes nothing"
        );
        send_injected(&hub, "300", &background_start(&home, "resume", COPY)).await;
        assert_eq!(
            fork_origin_of(&hub, "s1"),
            origin(COPY, &[ORIGINAL]),
            "a same-id start keeps it"
        );
        send_injected(&hub, "400", &background_start(&home, "fork", COPY2)).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some(COPY2));
        assert_eq!(
            fork_origin_of(&hub, "s1"),
            origin(COPY2, &[COPY, ORIGINAL]),
            "a second fork chains the first"
        );
        let transcript = home
            .join("projects")
            .join("proj")
            .join(format!("{BY_HAND}.jsonl"));
        let by_hand = serde_json::json!({
            "hook_event_name": "SessionStart",
            "source": "startup",
            "session_id": BY_HAND,
            "transcript_path": transcript,
        })
        .to_string();
        send_injected(&hub, "500", &by_hand).await;
        assert_eq!(conversation_id_of(&hub, "s1").as_deref(), Some(BY_HAND));
        assert_eq!(
            fork_origin_of(&hub, "s1"),
            None,
            "a Claude started by hand clears it"
        );
    }

    /// The fork origin `id`'s record holds.
    fn fork_origin_of(hub: &Hub, id: &str) -> Option<ForkOrigin> {
        let rec = hub.sessions.get(id).expect("session is in the registry");
        crate::sync::lock(&rec).fork_origin.clone()
    }

    const COPY: &str = "8a76770f-d515-450c-ae35-3e5087925cb6";
    const SPARE: &str = "8f7625ea-7465-43d7-9551-909b1de5ab0c";

    /// The `SessionStart` body for conversation `id`, started from `source`
    /// by the background host of the agent home `home`, its job folder made.
    fn background_start(home: &std::path::Path, source: &str, id: &str) -> String {
        std::fs::create_dir_all(home.join("jobs").join(&id[..8])).expect("create the job folder");
        let transcript = home
            .join("projects")
            .join("proj")
            .join(format!("{id}.jsonl"));
        serde_json::json!({
            "hook_event_name": "SessionStart",
            "source": source,
            "session_id": id,
            "transcript_path": transcript,
        })
        .to_string()
    }

    /// Posts the injected hook `body` for `s1` at `hook_time`.
    async fn send_injected(hub: &Hub, hook_time: &str, body: &str) {
        let response = build_loopback_router(hub.clone())
            .oneshot(hook_request(
                "s1",
                Some("test-token"),
                Some(hook_time),
                body,
            ))
            .await
            .expect("router answers");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    /// The background copies `id`'s record holds.
    fn background_copies_of(hub: &Hub, id: &str) -> Vec<String> {
        let rec = hub.sessions.get(id).expect("session is in the registry");
        crate::sync::lock(&rec).background_copies.clone()
    }

    /// A working, hook-driven record waiting on nothing, last stamped at 50.
    fn working_record() -> crate::session::SessionRecord {
        let mut rec = idle_record("s1");
        rec.status = SessionStatus::Working;
        rec.hook_driven = true;
        rec.last_hook_time = Some(50);
        rec.main_hook_time = Some(50);
        rec
    }

    /// Live and replayed, a move to the background leaves a working session
    /// working, and the record keeps both ids once each, in order.
    #[tokio::test]
    async fn a_background_move_leaves_a_working_session_working() {
        for held in [false, true] {
            let (hub, scratch) = test_hub("hook-background-working");
            let home = scratch.path().join("claude-home");
            if !held {
                hub.sessions.insert(working_record());
            }
            send_injected(&hub, "100", &background_start(&home, "fork", COPY)).await;
            send_injected(&hub, "200", &background_start(&home, "startup", SPARE)).await;
            send_injected(&hub, "300", &background_start(&home, "startup", SPARE)).await;
            if held {
                insert_held(&hub, working_record());
            }
            assert_eq!(
                snapshot_of(&hub, "s1").status,
                SessionStatus::Working,
                "held: {held}"
            );
            assert_eq!(
                background_copies_of(&hub, "s1"),
                [COPY, SPARE],
                "held: {held}"
            );
            assert_eq!(
                conversation_id_of(&hub, "s1").as_deref(),
                Some(COPY),
                "held: {held}"
            );
        }
    }

    /// An idle spare's start, however late, adds its id and touches nothing
    /// else: the pending prompt, the stamps and the recent actions stay.
    #[tokio::test]
    async fn a_background_spare_changes_only_the_list() {
        for (held, hook_time) in [(false, "40"), (false, "100"), (true, "100")] {
            let (hub, scratch) = test_hub("hook-background-spare-only");
            let home = scratch.path().join("claude-home");
            let mut rec = working_record();
            rec.status = SessionStatus::AwaitingInput;
            rec.pending_input = Some(protocol::PendingInput::Other {
                message: "approve?".to_owned(),
            });
            rec.recent_actions = vec!["before".to_owned()];
            let since = rec.status_since;
            let body = background_start(&home, "startup", SPARE);
            if held {
                send_injected(&hub, hook_time, &body).await;
                insert_held(&hub, rec);
            } else {
                hub.sessions.insert(rec);
                send_injected(&hub, hook_time, &body).await;
            }
            let rec = hub.sessions.get("s1").expect("the session");
            let rec = crate::sync::lock(&rec);
            let case = format!("held: {held}, at {hook_time}");
            assert_eq!(rec.background_copies, [SPARE], "{case}");
            assert_eq!(rec.status, SessionStatus::AwaitingInput, "{case}");
            assert_eq!(rec.status_since, since, "{case}");
            assert!(rec.pending_input.is_some(), "{case}");
            assert_eq!(rec.recent_actions, ["before"], "{case}");
            assert_eq!(rec.last_hook_time, Some(50), "{case}");
            assert_eq!(rec.conversation_id, None, "{case}");
            assert!(!rec.agent_in_shell, "{case}");
        }
    }

    /// A copy inherits the environment of the session that started the host,
    /// so a user-settings hook does not say whose copy it is.
    #[tokio::test]
    async fn a_user_hook_names_no_background_copy() {
        for held in [false, true] {
            let (hub, scratch) = test_hub("hook-background-user");
            let home = scratch.path().join("claude-home");
            if !held {
                hub.sessions.insert(idle_record("s1"));
            }
            send_user(&hub, "100", &background_start(&home, "startup", SPARE)).await;
            send_user(&hub, "200", &background_start(&home, "fork", COPY)).await;
            if held {
                insert_held(&hub, idle_record("s1"));
            }
            assert_eq!(
                background_copies_of(&hub, "s1"),
                Vec::<String>::new(),
                "held: {held}"
            );
            assert_eq!(
                conversation_id_of(&hub, "s1").as_deref(),
                Some(COPY),
                "held: {held}"
            );
        }
    }

    /// The id the hook wrote is the one an ended session's history entry
    /// carries.
    #[tokio::test]
    async fn hook_session_start_clear_reaches_the_history_entry() {
        let (hub, _scratch) = test_hub("hook-history-id");
        hub.sessions.insert(idle_record("s1"));
        hub.sessions.update("s1", |rec| {
            rec.conversation_id = Some("old-conv".to_owned());
        });
        apply_hook(
            &hub,
            r#"{"hook_event_name":"SessionStart","source":"clear","session_id":"new-conv"}"#,
            100,
        );
        let rec = hub.sessions.get("s1").expect("session is in the registry");
        let guard = crate::sync::lock(&rec);
        let entry = crate::history::entry_from_record(
            &guard,
            protocol::SessionEnd::TracerLost,
            chrono::Utc::now(),
        );
        assert_eq!(entry.conversation_id.as_deref(), Some("new-conv"));
    }
}
