//! An agent's start: its first screens, and the prompt held behind them.

use super::support::{
    COLS, ROWS, SESSION, SPINNER_ROW, advance, assert_heartbeat_holds_working, box_frame, frame,
    idle_frame, ms, pass_hold, scratch_dirs, start, start_in, test_record,
};
use crate::pty_state::{AgentReading, CHECK_DEBOUNCE, agent_reading};
use crate::screen::fixture_screen::screen_from;
use crate::screen::rules::CompiledRules;
use crate::screen::{Screen, SharedScreen};
use crate::session::SessionRegistry;
use agent_api::{LineMatcher, ScreenRegion, ScreenRule, ScreenRules, ScreenVerdict};
use protocol::SessionStatus;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[tokio::test(start_paused = true)]
async fn once_a_second_repaint_does_not_flicker_plain_shell() {
    let h = start("shell", true);
    pass_hold().await;
    assert_heartbeat_holds_working(&h).await;
}

#[tokio::test(start_paused = true)]
async fn a_spinner_promotes_idle_after_one_debounce() {
    let h = start("promote", false);
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(CHECK_DEBOUNCE * 3 / 4).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "read before the output settled"
    );
    advance(ms(15)).await;
    assert_eq!(h.status(), SessionStatus::Working);
}

/// Rules made of one regex rule: a row reading exactly `BUSY` is working.
fn busy_rules() -> Arc<CompiledRules> {
    Arc::new(
        CompiledRules::try_compile(&ScreenRules {
            rules: vec![ScreenRule {
                name: "busy".to_string(),
                priority: 100,
                region: ScreenRegion::BottomNonEmpty { rows: 4 },
                matcher: LineMatcher::Regex("^BUSY$".to_string()),
                not: Vec::new(),
                verdict: ScreenVerdict::Working,
            }],
        })
        .expect("the busy rule compiles"),
    )
}

#[tokio::test(start_paused = true)]
async fn a_regex_rule_in_a_plugin_rule_set_decides_the_status() {
    let h = start_in(
        scratch_dirs("plugin-regex"),
        false,
        test_record(SESSION),
        busy_rules(),
    );
    pass_hold().await;
    h.chunk(frame(&["BUSY"]));
    advance(CHECK_DEBOUNCE + ms(15)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the plugin's regex rule did not set the status"
    );
}

#[tokio::test(start_paused = true)]
async fn a_plugin_without_rules_never_writes_a_status() {
    let empty = Arc::new(
        CompiledRules::try_compile(&ScreenRules::default()).expect("an empty table compiles"),
    );
    let h = start_in(
        scratch_dirs("plugin-empty"),
        false,
        test_record(SESSION),
        empty,
    );
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(5)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a session whose plugin has no rules took a status from its screen"
    );
}

#[test]
fn agent_up_reads_the_plugins_rules() {
    let registry = SessionRegistry::new(scratch_dirs("agent-up"));
    let screen: SharedScreen = Arc::new(Mutex::new(Screen::new(COLS, ROWS)));
    let mut record = test_record(SESSION);
    record.screen = Some(Arc::clone(&screen));
    registry.insert(record);
    screen.lock().expect("screen lock").feed(&idle_frame(&[]));
    assert_eq!(
        agent_reading(&registry, SESSION),
        AgentReading::Ready,
        "Claude's idle prompt box did not count as the agent up"
    );
    screen
        .lock()
        .expect("screen lock")
        .feed(&box_frame(&[], &["PS C:\\work>"]));
    assert_eq!(
        agent_reading(&registry, SESSION),
        AgentReading::Starting { shell_prompt: true },
        "a shell prompt on the last row counted as the agent up"
    );
}

/// The "New MCP server found" dialog Claude shows at start in a folder
/// whose `.mcp.json` names a server it has not been told about.
fn mcp_server_screen() -> String {
    let rule = "─".repeat(120);
    [
        "PS C:\\work> claude",
        "",
        rule.as_str(),
        "  New MCP server found in this project: rt-driver",
        "",
        "  MCP servers may execute code or access system resources. All tool calls require approval.",
        "",
        "    Use this MCP server",
        "    Use this and all future MCP servers in this project",
        "  ❯ Continue without using this MCP server",
        "",
        "  Enter to confirm · Esc to cancel",
    ]
    .join("\r\n")
}

/// The reading of a registry whose session shows `text`.
fn reading_of(tag: &str, text: &str) -> AgentReading {
    let registry = SessionRegistry::new(scratch_dirs(tag));
    let mut record = test_record(SESSION);
    record.screen = Some(Arc::new(Mutex::new(screen_from(text))));
    registry.insert(record);
    agent_reading(&registry, SESSION)
}

/// A registry whose session shows Claude's folder-trust dialog.
fn trust_registry(tag: &str) -> Arc<SessionRegistry> {
    let registry = SessionRegistry::new(scratch_dirs(tag));
    let mut record = test_record(SESSION);
    let trust = include_str!("../../screen/fixtures/claude--trust-prompt.txt");
    record.screen = Some(Arc::new(Mutex::new(screen_from(trust))));
    registry.insert(record);
    registry
}

/// Start a chain on `pty` that types the launch line, then holds the
/// first prompt on `registry`'s reading of its session.
fn hold_first_prompt(registry: &Arc<SessionRegistry>, pty: &Arc<crate::pty::PtyHandle>) {
    use protocol::{InjectorStartup, InjectorStep, PromptInjector};
    let registry = Arc::clone(registry);
    let agent_up: crate::inject::AgentUp = Box::new(move || agent_reading(&registry, SESSION));
    let injector = |content: &str, startup| PromptInjector {
        steps: vec![InjectorStep::Text {
            content: content.to_owned(),
            newline: true,
        }],
        verify_mode_marker: None,
        startup,
    };
    let chain = vec![
        injector("claude", InjectorStartup::ShellPrompt),
        injector("hello", InjectorStartup::AgentTui),
    ];
    crate::inject::run_chain(
        SESSION.to_owned(),
        Arc::clone(pty),
        chain,
        Some(agent_up),
        agent_api::ReadySignal::default(),
    );
}

#[tokio::test(start_paused = true)]
async fn a_held_first_prompt_is_dropped_when_its_record_is_removed() {
    let registry = trust_registry("held-removed");
    let (pty, _input, _exit) = crate::history::test_support::recording_pty();
    hold_first_prompt(&registry, &pty);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(pty.first_prompt_held(), "held behind the trust dialog");
    registry.remove(SESSION);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !pty.first_prompt_held(),
        "the prompt of a removed session was still held"
    );
}

#[tokio::test(start_paused = true)]
async fn a_held_first_prompt_is_dropped_when_its_session_stops() {
    let registry = trust_registry("held-stopped");
    let (pty, _input, _exit) = crate::history::test_support::recording_pty();
    hold_first_prompt(&registry, &pty);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(pty.first_prompt_held(), "held behind the trust dialog");
    registry.update(SESSION, |record| record.status = SessionStatus::Stopped);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !pty.first_prompt_held(),
        "the prompt of a stopped session was still held"
    );
}

#[test]
fn agent_up_is_false_while_a_startup_dialog_holds_the_keys() {
    let trust = include_str!("../../screen/fixtures/claude--trust-prompt.txt");
    assert_eq!(
        reading_of("agent-up-trust", trust),
        AgentReading::Dialog,
        "the folder-trust dialog"
    );
    assert_eq!(
        reading_of("agent-up-mcp", &mcp_server_screen()),
        AgentReading::Dialog,
        "the new MCP server dialog"
    );
    assert_eq!(
        reading_of("agent-up-shell", "PS C:\\work> "),
        AgentReading::Starting { shell_prompt: true },
        "a shell prompt"
    );
}

/// Whether a queued first prompt stays held while the session shows
/// `capture`, a startup dialog, and the agent reads as in a dialog.
async fn startup_hold_keeps_the_first_prompt_behind(tag: &str, capture: &str) {
    let registry = SessionRegistry::new(scratch_dirs(tag));
    let mut record = test_record(SESSION);
    record.screen = Some(Arc::new(Mutex::new(screen_from(capture))));
    registry.insert(record);
    assert_eq!(
        agent_reading(&registry, SESSION),
        AgentReading::Dialog,
        "{tag}: the dialog holds the keys"
    );
    let (pty, _input, _exit) = crate::history::test_support::recording_pty();
    hold_first_prompt(&registry, &pty);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(pty.first_prompt_held(), "{tag}: held behind the dialog");
}

#[tokio::test(start_paused = true)]
async fn startup_hold_keeps_the_first_prompt_behind_the_auto_mode_dialog() {
    startup_hold_keeps_the_first_prompt_behind(
        "hold-auto-mode",
        include_str!("../../screen/fixtures/v330-auto-mode.txt"),
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn startup_hold_keeps_the_first_prompt_behind_the_mcp_servers_dialog() {
    startup_hold_keeps_the_first_prompt_behind(
        "hold-mcp-servers",
        include_str!("../../screen/fixtures/v330-mcp-servers.txt"),
    )
    .await;
}
