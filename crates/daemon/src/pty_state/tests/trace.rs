//! What the `status_trace` log target records.

use super::support::{
    LogCapture, advance, idle_frame, ms, pass_hold, permission_frame, start,
    status_trace_subscriber,
};
use protocol::SessionStatus;

#[tokio::test(start_paused = true)]
async fn a_screen_status_change_logs_the_rule_that_fired() {
    let capture = LogCapture::default();
    let _guard = tracing::subscriber::set_default(status_trace_subscriber(capture.clone()));
    let h = start("status-trace", false);
    pass_hold().await;
    h.chunk(permission_frame());
    advance(ms(50)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the dialog raises the prompt"
    );
    let text = capture.text();
    assert!(
        text.contains("status changed by a screen read"),
        "the screen's cause line is missing: {text}"
    );
    assert!(text.contains("to=AwaitingInput"), "{text}");
    assert!(
        text.contains("rule=Some("),
        "the rule that fired is not named: {text}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unchanged_screen_read_logs_nothing() {
    let capture = LogCapture::default();
    let _guard = tracing::subscriber::set_default(status_trace_subscriber(capture.clone()));
    let h = start("status-trace-steady", false);
    pass_hold().await;
    for _ in 0..5 {
        h.chunk(idle_frame(&[]));
        advance(ms(200)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the screen shows idle throughout"
    );
    let text = capture.text();
    assert!(
        !text.contains("status changed by a screen read"),
        "an unchanged read logged a change: {text}"
    );
}
