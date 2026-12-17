//! A plain shell moving between its classifier and an agent's screen.

use super::support::{
    Harness, PROMPT_ROW, SESSION, SPINNER_ROW, advance, frame, hook_record, idle_frame, main_stamp,
    ms, pass_hold, pending_input, permission_frame, restored_prompt_record, scratch_dirs,
    set_hook_working, settle, shell_output, shell_prompt_frame, start, start_record,
};
use crate::pty_state::screen_write::hand_shell_back;
use crate::pty_state::shell_watch::HOOK_END_HOLD;
use crate::pty_state::status::record_status;
use crate::pty_state::{CHECK_DEBOUNCE, SHELL_IDLE_AFTER};
use crate::session::SessionRegistry;
use protocol::SessionStatus;
use std::time::Duration;

/// A hook-driven `Working` whose CLI has ended must still demote: the
/// clear leaves `hook_driven` false, and the local state may never have
/// seen the `Working` chunk.
#[tokio::test(start_paused = true)]
async fn plain_shell_demotes_a_working_record_after_its_hooks_end() {
    let h = start("shell-hooks-ended", true);
    h.set_record(|record| {
        record.status = SessionStatus::Working;
        record.hook_driven = false;
    });
    tokio::time::sleep(SHELL_IDLE_AFTER + Duration::from_millis(50)).await;
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "silence demotes a Working left by ended hooks"
    );
}

/// The shell classifier never overwrites a hook-reported prompt, and the
/// prompt holds while its dialog shows.
#[tokio::test(start_paused = true)]
async fn hook_plain_shell_awaiting_input_holds_while_the_prompt_shows() {
    let h = start_record(
        "shell-hook-awaiting",
        true,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
    for tick in 0..50 {
        h.chunk(permission_frame());
        advance(ms(20)).await;
        assert_eq!(
            h.status(),
            SessionStatus::AwaitingInput,
            "repaint {tick}: the dialog's output moved a hook-reported prompt"
        );
    }
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the dialog on screen did not hold the prompt"
    );
}

/// A hook-reported prompt in a plain shell dismissed without a hook leaves
/// Claude's idle box on screen: it demotes once the window closes, and
/// hooks still drive the shell.
#[tokio::test(start_paused = true)]
async fn hook_plain_shell_awaiting_input_demotes_once_the_prompt_is_gone() {
    let h = start_record(
        "shell-hook-prompt-gone",
        true,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(ms(299)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the idle box demoted before the window closed"
    );
    advance(ms(401)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box demotes after the window"
    );
    assert!(h.hook_driven(), "Claude's idle box released the hooks");
}

/// Once a `SessionEnd` has released a plain shell from its hooks, the
/// classifier is held off for `HOOK_END_HOLD`, then promotes on the shell's
/// own output again.
#[tokio::test(start_paused = true)]
async fn plain_shell_classifier_runs_again_after_hook_driven_clears() {
    let h = start("shell-hook-release-promote", true);
    pass_hold().await;
    set_hook_working(&h, 1);
    settle().await;
    h.set_record(|record| {
        record.hook_driven = false;
        record.status = SessionStatus::Idle;
        record.last_hook_time = Some(2);
    });
    settle().await;
    h.heartbeat(0);
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the agent's exit output read as shell work during the hold"
    );
    advance(HOOK_END_HOLD + Duration::from_secs(1)).await;
    h.heartbeat(1);
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the shell classifier promotes on its own output again"
    );
}

/// A plain shell without hooks still promotes on its own output.
#[tokio::test(start_paused = true)]
async fn non_hook_plain_shell_promotes_on_its_own_output() {
    let h = start("shell-promote", true);
    pass_hold().await;
    assert_eq!(h.status(), SessionStatus::Idle);
    h.heartbeat(0);
    settle().await;
    assert_eq!(h.status(), SessionStatus::Working);
}

#[tokio::test(start_paused = true)]
async fn a_hook_driven_shell_with_the_spinner_stays_working() {
    let h = start_record("shell-spinner", true, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a quiet shell still showing Claude's spinner demoted hook-reported work"
    );
    assert!(
        h.hook_driven(),
        "the spinner is Claude's: hooks still drive"
    );
}

#[tokio::test(start_paused = true)]
async fn a_hook_driven_shell_dialog_raises_one_attention() {
    let mut h = start_record("shell-dialog", true, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.chunk(permission_frame());
    advance(ms(50)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the dialog raises the prompt at once"
    );
    assert_eq!(h.attentions(), 1, "one Attention on entry");
    for _ in 0..20 {
        h.chunk(permission_frame());
        advance(ms(20)).await;
    }
    assert_eq!(
        h.attentions(),
        0,
        "repaints of the same dialog raised Attention"
    );
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
}

#[tokio::test(start_paused = true)]
async fn a_shell_prompt_after_claude_ends_leaves_claude_mode() {
    let h = start_record(
        "shell-claude-ends",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(shell_prompt_frame());
    advance(ms(299)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the shell prompt demoted before the window closed"
    );
    assert!(h.hook_driven(), "hooks released before the window closed");
    advance(ms(401)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "claude's end leaves the turn"
    );
    assert!(!h.hook_driven(), "claude's end hands the shell back");
}

#[tokio::test(start_paused = true)]
async fn a_killed_claude_with_no_session_end_returns_the_shell_classifier() {
    let h = start_record(
        "shell-claude-killed",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(shell_prompt_frame());
    advance(ms(700)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "claude's end leaves the turn"
    );
    assert!(!h.hook_driven(), "claude's end hands the shell back");
    h.chunk(shell_output());
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the shell classifier promotes on its own output again"
    );
}

/// Nanoseconds since the Unix epoch, the clock the hook shim stamps
/// events with.
fn hook_clock() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is past the epoch")
        .as_nanos()
}

/// Deliver the user-layer hook `body` stamped `time` the way the hook
/// route does: dropped when the user rule drops it, else applied.
fn user_hook(h: &Harness, time: u128, body: &serde_json::Value) {
    let report = agent_registry::plugin(&agent_registry::default_agent())
        .expect("the default agent is registered")
        .map_hook_event(body, None)
        .expect("the payload maps to a report");
    h.set_record(|record| {
        if !crate::hook_status::user_rule_drops(record, Some(time), body) {
            crate::hook_status::apply_to_record(record, Some(time), &report);
        }
    });
}

/// A shell running a turn pinned to the conversation `dead` by a hook
/// stamped `stamp`, its watcher started and past its first hold.
async fn start_dead_run(tag: &str, stamp: u128) -> Harness {
    let mut record = hook_record(SessionStatus::Working);
    record.conversation_id = Some("dead".to_owned());
    record.last_hook_time = Some(stamp);
    record.main_hook_time = Some(stamp);
    let h = start_record(tag, true, record);
    pass_hold().await;
    h
}

/// A shell pinned to the conversation `dead` by a hook stamped just
/// before now, handed back after its agent died without `SessionEnd`;
/// answers the harness and the stamp the record held.
async fn hand_back_a_dead_run(tag: &str) -> (Harness, u128) {
    let stamp = hook_clock() - 1_000_000;
    let h = start_dead_run(tag, stamp).await;
    h.chunk(shell_prompt_frame());
    advance(ms(700)).await;
    assert!(!h.hook_driven(), "the dead run's end hands the shell back");
    (h, stamp)
}

#[tokio::test(start_paused = true)]
async fn a_next_agents_session_start_stamped_before_the_hand_back_write_still_applies() {
    let h = start_dead_run("shell-next-start-in-window", hook_clock() - 1_000_000).await;
    h.chunk(shell_prompt_frame());
    // The first check reads the prompt and opens the window.
    advance(CHECK_DEBOUNCE + ms(10)).await;
    assert!(h.hook_driven(), "the window has not confirmed yet");
    // The hook clock is the wall clock, which a paused runtime leaves
    // running: let it pass the window's opening, stamp the next agent's
    // start, and let it pass that stamp before the hand-back writes.
    std::thread::sleep(ms(5));
    let started = hook_clock();
    std::thread::sleep(ms(5));
    advance(ms(700)).await;
    assert!(!h.hook_driven(), "the dead run's end hands the shell back");
    let start = serde_json::json!({
        "hook_event_name": "SessionStart",
        "source": "startup",
        "session_id": "next",
    });
    user_hook(&h, started, &start);
    settle().await;
    let rec = h.registry.get(SESSION).expect("session registered");
    let rec = rec.lock().expect("record lock");
    assert!(rec.hook_driven, "the next agent's start was refused");
    assert_eq!(rec.conversation_id.as_deref(), Some("next"));
}

#[tokio::test(start_paused = true)]
async fn a_dead_runs_late_hook_after_hand_back_does_not_pin_again() {
    let (h, stamp) = hand_back_a_dead_run("shell-dead-late-hook").await;
    // The dead run's shim stamped this before the hand-back, and it
    // lands after it.
    let late = serde_json::json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": "dead",
    });
    user_hook(&h, stamp + 1, &late);
    settle().await;
    assert!(
        !h.hook_driven(),
        "a late event of the dead run pinned the shell again"
    );
}

#[tokio::test(start_paused = true)]
async fn the_next_agents_hooks_apply_after_a_killed_agent_hands_back() {
    let (h, _) = hand_back_a_dead_run("shell-next-agent-hooks").await;
    let start = serde_json::json!({
        "hook_event_name": "SessionStart",
        "source": "startup",
        "session_id": "next",
    });
    user_hook(&h, hook_clock() + 1, &start);
    settle().await;
    let rec = h.registry.get(SESSION).expect("session registered");
    let rec = rec.lock().expect("record lock");
    assert!(rec.hook_driven, "the next agent's hooks drive the shell");
    assert_eq!(rec.conversation_id.as_deref(), Some("next"));
}

#[tokio::test(start_paused = true)]
async fn a_hook_arriving_mid_window_keeps_claude_mode() {
    let h = start_record(
        "shell-hook-mid-window",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(shell_prompt_frame());
    advance(ms(100)).await;
    h.set_record(main_stamp);
    advance(ms(690)).await;
    assert!(
        h.hook_driven(),
        "a window opened before a newer hook event still released the hooks"
    );
    assert_eq!(h.status(), SessionStatus::Working);
    // The turn the hook reported repaints Claude's spinner.
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(10)).await;
    assert!(h.hook_driven(), "claude's spinner released the hooks");
    assert_eq!(h.status(), SessionStatus::Working);
}

#[tokio::test(start_paused = true)]
async fn claude_typed_without_hooks_enters_claude_mode() {
    let h = start("shell-claude-no-hooks", true);
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_millis(1500)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "Claude's idle box did not end the shell classifier's work"
    );
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(50)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "Claude's spinner promotes at once"
    );
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a quiet spinner demoted a shell running claude"
    );
    assert!(!h.hook_driven(), "the screen set the hooks' flag");
}

#[tokio::test(start_paused = true)]
async fn a_title_left_behind_does_not_hold_claude_mode() {
    let h = start_record(
        "shell-stale-title",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    let mut titled = "\x1b]0;◐ Fixing tests\x07".as_bytes().to_vec();
    titled.extend(shell_prompt_frame());
    h.chunk(titled);
    advance(ms(299)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the shell prompt demoted before the window closed"
    );
    advance(ms(401)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a working title held claude mode"
    );
    assert!(!h.hook_driven(), "a working title kept the hooks");
}

/// A command run under whatever the grid shows: its output rows, then the
/// prompt back.
fn command_run() -> Vec<u8> {
    let rows: Vec<String> = (0..12)
        .map(|n| format!("-a---          10/22/2026  9:{n:02} AM           {n}042 file{n}.txt"))
        .collect();
    format!("\r\n{}\r\nPS C:\\work> ", rows.join("\r\n")).into_bytes()
}

#[tokio::test(start_paused = true)]
async fn a_killed_claude_leaves_its_frame_but_the_prompt_ends_claude_mode() {
    let h = start_record(
        "shell-killed-frame",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(100)).await;
    h.chunk(PROMPT_ROW.to_vec());
    advance(ms(299)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the prompt row demoted before the window closed"
    );
    assert!(h.hook_driven(), "hooks released before the window closed");
    advance(ms(401)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "claude's end leaves the turn"
    );
    assert!(
        !h.hook_driven(),
        "the prompt under claude's frame kept claude mode"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unknown_claude_screen_keeps_claude_mode() {
    let mut record = hook_record(SessionStatus::AwaitingInput);
    record.pending_input = Some(protocol::PendingInput::Permission {
        tool_name: "Bash".to_owned(),
        summary: "cargo build".to_owned(),
    });
    let h = start_record("shell-unknown-screen", true, record);
    pass_hold().await;
    h.chunk(frame(&[
        "  Opening the external editor…",
        "",
        "  Save and close the editor to continue",
    ]));
    advance(Duration::from_secs(3)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a screen no rule matches ended claude"
    );
    assert!(
        h.hook_driven(),
        "a screen no rule matches released the hooks"
    );
    assert!(
        pending_input(&h).is_some(),
        "the pending prompt was dropped"
    );
}

#[tokio::test(start_paused = true)]
async fn a_leftover_box_after_exit_does_not_reenter_claude_mode() {
    let h = start_record("shell-leftover-box", true, hook_record(SessionStatus::Idle));
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(ms(100)).await;
    h.chunk(PROMPT_ROW.to_vec());
    advance(ms(700)).await;
    assert!(!h.hook_driven(), "the prompt ends claude mode");
    for run in 0..2 {
        h.chunk(command_run());
        settle().await;
        assert_eq!(
            h.status(),
            SessionStatus::Working,
            "run {run}: the classifier did not promote on command output"
        );
        advance(SHELL_IDLE_AFTER + ms(500)).await;
        assert_eq!(
            h.status(),
            SessionStatus::Idle,
            "run {run}: the classifier's idle tick did not end the command"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_reattached_shell_at_a_dialog_raises_no_second_attention() {
    let mut h = start_record("shell-reattach-dialog", true, restored_prompt_record());
    let mut replay = shell_output();
    replay.extend(permission_frame());
    h.chunk(replay);
    advance(Duration::from_secs(3)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the replay moved the restored prompt"
    );
    assert!(
        pending_input(&h).is_some(),
        "the replay dropped the pending prompt"
    );
    assert_eq!(
        h.attentions(),
        0,
        "the replayed dialog raised Attention again"
    );
}

/// A hook event already on the record but not yet broadcast, landing
/// between the leave window's last read and its write, refuses the write.
#[test]
fn a_hook_landing_before_the_leave_write_keeps_hook_driven() {
    let registry = SessionRegistry::new(scratch_dirs("leave-race"));
    registry.insert(hook_record(SessionStatus::Working));
    let read = record_status(&registry, SESSION).expect("the session is registered");
    {
        let record = registry.get(SESSION).expect("session registered");
        main_stamp(&mut record.lock().expect("record lock"));
    }
    assert_eq!(
        hand_shell_back(&registry, SESSION, read, 0),
        None,
        "the leave write landed over a newer hook event"
    );
    let record = registry.get(SESSION).expect("session registered");
    let guard = record.lock().expect("record lock");
    assert!(guard.hook_driven, "the leave write released the hooks");
    assert_eq!(guard.status, SessionStatus::Working);
}
