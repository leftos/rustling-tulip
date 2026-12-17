//! Promotion of a plain shell to an agent session, the hand back, and typed
//! launches.

use super::support::{
    COLS, Harness, PROMPT_ROW, ROWS, SESSION, SPINNER_ROW, advance, agent_exits, burst, frame,
    hook_record, idle_frame, ms, pass_hold, permission_frame, promotion, scratch_dirs,
    set_hook_working, settle, shell_prompt_frame, start, start_record, start_record_launching,
    terminal_title, test_record, waiting,
};
use crate::pty_state::screen_write::hand_shell_back;
use crate::pty_state::shell_watch::HOOK_END_HOLD;
use crate::pty_state::status::record_status;
use crate::pty_state::{LAUNCH_HOLD, SHELL_IDLE_AFTER, ShellLaunch};
use crate::screen::{Screen, SharedScreen};
use crate::session::{SessionRecord, SessionRegistry};
use chrono::Utc;
use protocol::{SessionMode, SessionStatus};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[test]
fn hand_shell_back_on_an_agent_in_shell_record_announces_once() {
    let registry = SessionRegistry::new(scratch_dirs("hand-back-announce"));
    let mut record = hook_record(SessionStatus::Working);
    record.agent_in_shell = true;
    record.shell_label = Some("pwsh".to_owned());
    record.program_name = Some("claude".to_owned());
    record.work = crate::background_work::BackgroundWork {
        tasks: vec![crate::background_work::WorkTask {
            id: "b1".to_owned(),
            kind: agent_api::hook_vocabulary::StopTaskKind::Shell { command: None },
            description: "sleep".to_owned(),
            since: chrono::DateTime::from_timestamp_nanos(1),
        }],
        wakeups: Vec::new(),
    };
    registry.insert(record);
    let mut events = registry.subscribe();
    let read = record_status(&registry, SESSION).expect("the session is registered");
    assert!(hand_shell_back(&registry, SESSION, read, 0).is_some());
    assert_eq!(agent_exits(&mut events), 1, "the agent's end is announced");
    {
        let record = registry.get(SESSION).expect("session registered");
        let guard = record.lock().expect("record lock");
        assert_eq!(guard.program_name.as_deref(), Some("pwsh"));
        assert_eq!(
            guard.work,
            crate::background_work::BackgroundWork::default(),
            "the agent's work ended with it"
        );
    }

    // The agent runs again without a `SessionStart` (no hooks) and ends.
    registry.update(SESSION, |rec| rec.hook_driven = true);
    let read = record_status(&registry, SESSION).expect("the session is registered");
    assert!(hand_shell_back(&registry, SESSION, read, 0).is_some());
    assert_eq!(agent_exits(&mut events), 0, "one run announces once");
}

#[test]
fn hand_shell_back_clears_an_agent_in_shell_records_title() {
    let registry = SessionRegistry::new(scratch_dirs("hand-back-title"));
    let mut record = hook_record(SessionStatus::Working);
    record.agent_in_shell = true;
    record.shell_label = Some("pwsh".to_owned());
    record.program_name = Some("claude".to_owned());
    record.terminal_title = Some("✳ Claude Code".to_owned());
    registry.insert(record);
    let read = record_status(&registry, SESSION).expect("the session is registered");
    assert!(hand_shell_back(&registry, SESSION, read, 0).is_some());
    let record = registry.get(SESSION).expect("session registered");
    let guard = record.lock().expect("record lock");
    assert_eq!(guard.terminal_title, None, "the agent's title left with it");
}

/// A plain shell record running `pwsh`, the way its spawn left it.
fn pwsh_plain_shell() -> SessionRecord {
    let mut record = test_record(SESSION);
    record.mode = SessionMode::PlainShell;
    record.program_name = Some("pwsh".to_owned());
    record
}

/// The tag the default agent's leaf shows.
fn agent_tag() -> String {
    agent_registry::plugin(&agent_registry::default_agent())
        .expect("the default agent is registered")
        .descriptor()
        .tag
        .clone()
}

#[tokio::test(start_paused = true)]
async fn agent_shown_promotes_a_plain_shell() {
    let h = start_record("shell-promote", true, pwsh_plain_shell());
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        promotion(&h),
        (
            true,
            Some("pwsh".to_owned()),
            Some(agent_registry::default_agent()),
            Some(agent_tag())
        ),
        "the screen's agent promotes the shell"
    );
    let snap = h
        .registry
        .get(SESSION)
        .map(|rec| rec.lock().expect("record lock").snapshot())
        .expect("session registered");
    assert_eq!(snap.mode, SessionMode::Interactive);
    assert_eq!(snap.agent, Some(agent_registry::default_agent()));
    assert_eq!(agent_exits(&mut events), 0, "no exit at promotion");
}

#[tokio::test(start_paused = true)]
async fn agent_shown_again_after_exit_restarts_without_promoting_anew() {
    let h = start_record("shell-promote-again", true, pwsh_plain_shell());
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    h.set_record(|rec| rec.conversation_id = Some("c-first".to_owned()));
    settle().await;
    h.chunk(shell_prompt_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(agent_exits(&mut events), 1, "the agent's end is announced");
    assert_eq!(
        promotion(&h),
        (
            true,
            Some("pwsh".to_owned()),
            Some(agent_registry::default_agent()),
            Some("pwsh".to_owned())
        ),
        "the shell stays promoted with its leaf on the shell"
    );

    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        promotion(&h),
        (
            true,
            Some("pwsh".to_owned()),
            Some(agent_registry::default_agent()),
            Some(agent_tag())
        ),
        "the later run names the agent again"
    );
    {
        let rec = h.registry.get(SESSION).expect("session registered");
        let guard = rec.lock().expect("record lock");
        assert_eq!(
            guard.conversation_id, None,
            "the later run looks for its own conversation"
        );
    }
    h.chunk(shell_prompt_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        agent_exits(&mut events),
        1,
        "the later run's end is announced"
    );
}

#[tokio::test(start_paused = true)]
async fn agent_shown_on_an_agent_spawned_shell_does_not_promote() {
    let mut record = test_record(SESSION);
    record.agent_in_shell = true;
    record.shell_label = Some("pwsh".to_owned());
    record.program_name = Some("pwsh".to_owned());
    let h = start_record_launching("shell-spawned-no-promote", record, ShellLaunch::AgentTyped);
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        promotion(&h),
        (true, Some("pwsh".to_owned()), None, Some("pwsh".to_owned())),
        "an agent session's record is left to its hooks"
    );
    let rec = h.registry.get(SESSION).expect("session registered");
    assert_eq!(
        rec.lock().expect("record lock").mode,
        SessionMode::Interactive
    );
}

#[tokio::test(start_paused = true)]
async fn agent_exit_deregisters_the_promotion_waiter() {
    let h = start_record("shell-promote-deregister", true, pwsh_plain_shell());
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    // The waiter the promotion looks for its conversation with.
    let plugin = agent_registry::plugin(&agent_registry::default_agent())
        .expect("the default agent is registered");
    h.registry
        .discovery()
        .register(crate::conversations::discovery::Waiter::new(
            SESSION.to_owned(),
            crate::conversations::discovery::promotion_baseline(
                plugin,
                agent_api::ResolvedRows::default(),
                std::path::PathBuf::from(r"D:\promotion-deregister"),
                Utc::now(),
                None,
            ),
        ));
    assert!(waiting(&h));

    h.chunk(shell_prompt_frame());
    advance(Duration::from_secs(1)).await;
    assert!(
        !waiting(&h),
        "the agent's end takes the promoted shell's waiter out"
    );
}

#[tokio::test(start_paused = true)]
async fn recovered_shell_with_a_hook_agent_is_not_promoted() {
    let mut record = pwsh_plain_shell();
    record.hook_agent = Some(agent_registry::default_agent());
    let h = start_record("shell-recovered-no-promote", true, record);
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        promotion(&h),
        (
            false,
            None,
            Some(agent_registry::default_agent()),
            Some("pwsh".to_owned())
        ),
        "a recovered shell's hooks own its agent"
    );
    let snap = h
        .registry
        .get(SESSION)
        .map(|rec| rec.lock().expect("record lock").snapshot())
        .expect("session registered");
    assert_eq!(snap.mode, SessionMode::PlainShell);
}

fn after_exit_frame(prompt: &str) -> Vec<u8> {
    frame(&["[fake-claude] ready (pid: 1)", "[fake-claude] bye", prompt])
}

/// Wider than the harness's 140-column grid, so it soft-wraps.
fn wrapped_pwsh_prompt() -> String {
    format!(r"PS X:\{}delve> ", r"a-long-folder-name\".repeat(8))
}

#[tokio::test(start_paused = true)]
async fn promoted_shell_sees_its_agent_end_under_a_soft_wrapped_pwsh_prompt() {
    let h = start_record("shell-promote-wrapped", true, pwsh_plain_shell());
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    h.chunk(after_exit_frame(&wrapped_pwsh_prompt()));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        agent_exits(&mut events),
        1,
        "the agent's end under a soft-wrapped prompt is announced"
    );
    assert_eq!(
        promotion(&h).3,
        Some("pwsh".to_owned()),
        "the leaf names the shell again"
    );
}

#[tokio::test(start_paused = true)]
async fn promoted_shell_sees_its_agent_end_under_git_bashs_two_row_prompt() {
    let mut record = pwsh_plain_shell();
    record.program_name = Some("bash".to_owned());
    let h = start_record("shell-promote-git-bash", true, record);
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    h.chunk(frame(&[
        "[fake-claude] ready (pid: 1)",
        "[fake-claude] bye",
        "",
        "lefto@LEFTOS-PC UCRT64 /c",
        "$ ",
    ]));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        agent_exits(&mut events),
        1,
        "the agent's end under Git Bash's `$` row is announced"
    );
}

/// An exit frame whose prompt is Git Bash's `$` row.
fn git_bash_exit_frame() -> Vec<u8> {
    frame(&[
        "[fake-claude] ready (pid: 1)",
        "[fake-claude] bye",
        "",
        "lefto@LEFTOS-PC UCRT64 /c",
        "$ ",
    ])
}

#[tokio::test(start_paused = true)]
async fn promoted_shell_hand_back_clears_the_agents_terminal_title() {
    let mut record = pwsh_plain_shell();
    record.program_name = Some("bash".to_owned());
    let h = start_record("shell-title-hand-back", true, record);
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    h.set_record(|rec| rec.terminal_title = Some("✳ Claude Code".to_owned()));
    h.chunk(git_bash_exit_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(terminal_title(&h), None, "the agent's title left with it");
}

/// A burst of more lines than the output channel holds, sent while the
/// watcher cannot run, reaches the grid whole: every byte is applied and
/// the rows match a grid fed every chunk.
#[tokio::test(start_paused = true)]
async fn a_burst_past_the_channel_reaches_the_grid_whole() {
    let chunks: Vec<Vec<u8>> = (0..200)
        .map(|n| format!("line {n}\r\n").into_bytes())
        .collect();
    let ((rows, fed), (want_rows, want_fed)) = burst(&chunks, "burst-lines").await;
    assert_eq!(fed, want_fed, "bytes the grid applied of the burst");
    assert_eq!(rows, want_rows, "the grid after the burst");
}

/// A burst that does not scroll shows every chunk on the grid: the
/// numbers the channel would drop stay visible.
#[tokio::test(start_paused = true)]
async fn a_burst_past_the_channel_shows_every_chunk_on_the_grid() {
    let chunks: Vec<Vec<u8>> = (0..200).map(|n| format!("{n} ").into_bytes()).collect();
    let ((rows, _), (want_rows, _)) = burst(&chunks, "burst-words").await;
    assert_eq!(rows, want_rows, "the grid after the burst");
}

#[tokio::test(start_paused = true)]
async fn promoted_shell_keeps_the_shells_title_set_after_the_agent_ends() {
    let mut record = pwsh_plain_shell();
    record.program_name = Some("bash".to_owned());
    let h = start_record("shell-title-after-end", true, record);
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    h.set_record(|rec| rec.terminal_title = Some("✳ Claude Code".to_owned()));
    h.chunk(git_bash_exit_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(terminal_title(&h), None, "the agent's title left with it");
    crate::osc_title::watch(
        &h.registry,
        SESSION.to_string(),
        h.output.subscribe(),
        false,
    );
    h.chunk(b"\x1b]0;MINGW64:/c\x07".to_vec());
    advance(Duration::from_millis(100)).await;
    assert_eq!(
        terminal_title(&h),
        Some("MINGW64:/c".to_owned()),
        "the shell's own title is kept"
    );
}

#[tokio::test(start_paused = true)]
async fn promoted_shell_keeps_a_title_the_shell_set_before_the_hand_back() {
    let mut record = pwsh_plain_shell();
    record.program_name = Some("bash".to_owned());
    let h = start_record("shell-title-before-hand-back", true, record);
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    h.set_record(|rec| rec.terminal_title = Some("✳ Claude Code".to_owned()));
    h.chunk(git_bash_exit_frame());
    // The shell's prompt title lands before the hand-back's timer fires.
    h.set_record(|rec| rec.terminal_title = Some("MINGW64:/c".to_owned()));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        terminal_title(&h),
        Some("MINGW64:/c".to_owned()),
        "the shell's own title is kept"
    );
}

#[tokio::test(start_paused = true)]
async fn a_cleared_title_lets_the_same_title_through_again() {
    let h = start_record("shell-title-again", true, pwsh_plain_shell());
    pass_hold().await;
    crate::osc_title::watch(
        &h.registry,
        SESSION.to_string(),
        h.output.subscribe(),
        false,
    );
    h.chunk(b"\x1b]0;MINGW64:/c\x07".to_vec());
    advance(Duration::from_millis(100)).await;
    assert_eq!(terminal_title(&h), Some("MINGW64:/c".to_owned()));
    h.set_record(|rec| rec.terminal_title = None);
    h.chunk(b"\x1b]0;MINGW64:/c\x07".to_vec());
    advance(Duration::from_millis(100)).await;
    assert_eq!(
        terminal_title(&h),
        Some("MINGW64:/c".to_owned()),
        "a title cleared from the record comes back"
    );
}

/// The typed-agent case runs the same watcher and predicate.
#[tokio::test(start_paused = true)]
async fn typed_agent_sees_its_end_under_a_soft_wrapped_pwsh_prompt() {
    let mut record = test_record(SESSION);
    record.agent_in_shell = true;
    record.shell_label = Some("pwsh".to_owned());
    record.program_name = Some(agent_tag());
    let h = start_record_launching("shell-typed-wrapped", record, ShellLaunch::AgentTyped);
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    h.chunk(after_exit_frame(&wrapped_pwsh_prompt()));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        agent_exits(&mut events),
        1,
        "the typed agent's end under a soft-wrapped prompt is announced"
    );
}

/// Nushell's prompt on Windows as measured through `ConPTY` (0.116.1,
/// default config): marks ST-terminated, a right prompt after
/// `133;P;k=r`. No pattern reads it.
const NU_PROMPT: &str = "\x1b]133;A;k=i;click_events=1\x1b\\X:\\work> \x1b]133;P;k=r\x1b\\\x1b[41C 11/06/2026 11:01:02 AM\x1b]133;B\x1b\\";

/// fish 4's prompt with its own marks.
const FISH_PROMPT: &str = "\x1b]133;A\x07me@box ~> \x1b]133;B\x07";

/// The shell at `prompt`, the user's `claude` typed, the command's start
/// marked, and the agent's idle frame painted.
fn marked_agent_start(prompt: &str) -> Vec<u8> {
    let mut bytes = format!("{prompt}claude\r\n\x1b]133;C\x07").into_bytes();
    bytes.extend(idle_frame(&[]));
    bytes
}

/// The agent's exit lines, the command's end marked, and `prompt`.
fn marked_agent_end(prompt: &str) -> Vec<u8> {
    let mut bytes = frame(&["[fake-claude] ready (pid: 1)", "[fake-claude] bye", ""]);
    bytes.extend(format!("\x1b]133;D;0\x07{prompt}").into_bytes());
    bytes
}

#[tokio::test(start_paused = true)]
async fn promoted_shell_sees_its_agent_end_at_a_nushell_prompt_by_its_prompt_mark() {
    let mut record = pwsh_plain_shell();
    record.program_name = Some("nu".to_owned());
    let h = start_record("shell-promote-nu-mark", true, record);
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(marked_agent_start(NU_PROMPT));
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    h.chunk(marked_agent_end(NU_PROMPT));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        agent_exits(&mut events),
        1,
        "the agent's end at Nushell's marked prompt is announced"
    );
    assert_eq!(
        promotion(&h).3,
        Some("nu".to_owned()),
        "the leaf names the shell again"
    );
}

/// The typed-agent case runs the same watcher and predicate.
#[tokio::test(start_paused = true)]
async fn typed_agent_sees_its_end_at_a_fish_prompt_by_its_prompt_mark() {
    let mut record = test_record(SESSION);
    record.agent_in_shell = true;
    record.shell_label = Some("fish".to_owned());
    record.program_name = Some(agent_tag());
    let h = start_record_launching("shell-typed-fish-mark", record, ShellLaunch::AgentTyped);
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(marked_agent_start(FISH_PROMPT));
    advance(Duration::from_secs(1)).await;
    h.chunk(marked_agent_end(FISH_PROMPT));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        agent_exits(&mut events),
        1,
        "the typed agent's end at fish's marked prompt is announced"
    );
}

/// The agent's last frame stays painted above the marked prompt: the end
/// is seen, and the leftover frame does not promote the shell again.
#[tokio::test(start_paused = true)]
async fn an_agent_frame_left_above_a_marked_prompt_ends_the_run_and_is_not_promoted_again() {
    let mut record = pwsh_plain_shell();
    record.program_name = Some("fish".to_owned());
    let h = start_record("shell-promote-fish-leftover", true, record);
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(marked_agent_start(FISH_PROMPT));
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    let mut leftover = idle_frame(&[]);
    leftover.extend(format!("\r\n\x1b]133;D;0\x07{FISH_PROMPT}").into_bytes());
    h.chunk(leftover);
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        agent_exits(&mut events),
        1,
        "the agent's end under its leftover frame is announced"
    );
    advance(Duration::from_secs(3)).await;
    assert_eq!(
        promotion(&h).3,
        Some("fish".to_owned()),
        "the leftover frame restarted the agent"
    );
}

/// The prompt mark the shell painted before the agent started is not the
/// agent's end.
#[tokio::test(start_paused = true)]
async fn a_prompt_mark_before_the_agents_command_start_does_not_end_it() {
    let mut record = pwsh_plain_shell();
    record.program_name = Some("nu".to_owned());
    let h = start_record("shell-nu-mark-before", true, record);
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(marked_agent_start(NU_PROMPT));
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    h.chunk(idle_frame(&["working on it"]));
    advance(Duration::from_secs(3)).await;
    assert_eq!(agent_exits(&mut events), 0, "the running agent was ended");
    assert_eq!(promotion(&h).3, Some(agent_tag()));
}

/// A shell that marks its prompt but no command (pwsh with no
/// `PSReadLine`) keeps today's reading: its prompt mark alone ends nothing.
#[tokio::test(start_paused = true)]
async fn a_shell_marking_only_its_prompt_keeps_its_agent_running() {
    let h = start_record("shell-prompt-mark-only", true, pwsh_plain_shell());
    let mut events = h.registry.subscribe();
    pass_hold().await;
    let mut start = b"\x1b]133;A\x07PS C:\\work> \x1b]133;B\x07claude\r\n".to_vec();
    start.extend(idle_frame(&[]));
    h.chunk(start);
    advance(Duration::from_secs(1)).await;
    assert!(promotion(&h).0, "the shell is promoted");
    h.chunk(idle_frame(&["working on it"]));
    advance(Duration::from_secs(3)).await;
    assert_eq!(agent_exits(&mut events), 0, "the running agent was ended");
}

#[test]
fn agent_up_reads_the_prompt_mark() {
    let registry = SessionRegistry::new(scratch_dirs("agent-up-mark"));
    let screen: SharedScreen = Arc::new(Mutex::new(Screen::new(COLS, ROWS)));
    let mut record = test_record(SESSION);
    record.screen = Some(Arc::clone(&screen));
    registry.insert(record);
    screen
        .lock()
        .expect("screen lock")
        .feed(&marked_agent_start(FISH_PROMPT));
    assert_eq!(
        crate::pty_state::agent_reading(&registry, SESSION),
        crate::pty_state::AgentReading::Ready,
        "Claude's idle prompt box after a marked command start did not count as the agent up"
    );
    screen
        .lock()
        .expect("screen lock")
        .feed(format!("\r\n\x1b]133;D;0\x07{FISH_PROMPT}").as_bytes());
    assert_eq!(
        crate::pty_state::agent_reading(&registry, SESSION),
        crate::pty_state::AgentReading::Starting { shell_prompt: true },
        "fish's marked prompt under the agent's leftover frame counted as the agent up"
    );
}

#[tokio::test(start_paused = true)]
async fn promoted_shell_without_a_program_name_still_sees_its_agent_end() {
    let mut record = pwsh_plain_shell();
    record.program_name = None;
    let h = start_record("shell-promote-unnamed", true, record);
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    h.set_record(|rec| rec.conversation_id = Some("c-first".to_owned()));
    settle().await;
    h.chunk(shell_prompt_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(agent_exits(&mut events), 1, "the agent's end is announced");
    let (in_shell, shell_label, _, program_name) = promotion(&h);
    assert!(in_shell);
    assert!(shell_label.is_some(), "the shell has a label to go back to");
    assert_eq!(program_name, shell_label, "the leaf names the shell again");

    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    let rec = h.registry.get(SESSION).expect("session registered");
    assert_eq!(
        rec.lock().expect("record lock").conversation_id,
        None,
        "the later run is a restart, which looks for its own conversation"
    );
}

#[test]
fn redetected_sighting_with_no_change_does_not_broadcast() {
    let mut record = pwsh_plain_shell();
    record.agent_in_shell = true;
    record.shell_label = Some("pwsh".to_owned());
    record.hook_agent = Some(agent_registry::default_agent());
    record.program_name = Some(agent_tag());
    let registry = SessionRegistry::new(scratch_dirs("shell-redetected-quiet"));
    registry.insert(record);
    let mut events = registry.subscribe();

    crate::pty_state::agent_shown::agent_shown_in_shell(&registry, SESSION);

    assert!(
        events.try_recv().is_err(),
        "a sighting that changes nothing is not broadcast"
    );
}

#[tokio::test(start_paused = true)]
async fn leaving_claude_mode_clears_background() {
    let mut record = hook_record(SessionStatus::Idle);
    record.background = true;
    let h = start_record("shell-leave-background", true, record);
    pass_hold().await;
    h.chunk(shell_prompt_frame());
    advance(ms(700)).await;
    assert!(!h.hook_driven(), "the prompt ends claude mode");
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(!h.background(), "claude's background tasks outlived it");
}

#[tokio::test(start_paused = true)]
async fn a_keystroke_echo_just_after_leaving_claude_mode_stays_idle() {
    let h = start_record(
        "shell-leave-keystroke",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(50)).await;
    h.chunk(PROMPT_ROW.to_vec());
    advance(ms(400)).await;
    assert!(!h.hook_driven(), "the prompt ends claude mode");
    assert_eq!(h.status(), SessionStatus::Idle);
    h.input.send(1).expect("watcher still subscribed");
    h.chunk(b"d".to_vec());
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a keystroke echo read claude's last frames as command output"
    );
}

#[tokio::test(start_paused = true)]
async fn a_shell_spots_claude_only_once_its_output_settles() {
    let mut h = start("shell-settled-entry", true);
    pass_hold().await;
    for _ in 0..40 {
        h.chunk(permission_frame());
        advance(ms(20)).await;
    }
    assert_ne!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a check inside a burst spotted Claude"
    );
    assert_eq!(h.attentions(), 0);
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the settled dialog did not raise the prompt"
    );
    assert_eq!(h.attentions(), 1, "one Attention on entry");
}

/// The line a spawn types into the hosting shell to start the agent, as
/// pwsh echoes it: each token coloured, then the line break. The injector
/// types it straight into the PTY, so no input pulse comes with it.
fn launch_echo() -> Vec<u8> {
    let tokens = [
        "Set-Location",
        "-LiteralPath",
        "'C:\\work';",
        "&",
        "'C:\\Users\\me\\.local\\bin\\claude.exe'",
        "'--settings'",
        "'C:\\Users\\me\\AppData\\Roaming\\leftos\\rustling-tulip\\config\\sessions\\9f3831cc-bd1d-4674-b069-09ab9a68d2c2\\hook-settings.json'",
        "'--session-id'",
        "'bcae3a5b-f792-4e72-b15d-0654793af913'",
    ];
    let line: Vec<String> = tokens
        .iter()
        .map(|t| format!("\x1b[93m{t}\x1b[0m"))
        .collect();
    format!("{}\r\n", line.join(" ")).into_bytes()
}

/// A shell the spawn typed an agent's launch line into.
fn agent_typed(tag: &str) -> Harness {
    let mut record = test_record(SESSION);
    record.agent_in_shell = true;
    start_record_launching(tag, record, ShellLaunch::AgentTyped)
}

#[tokio::test(start_paused = true)]
async fn an_agent_launch_typed_into_the_shell_is_not_a_turn() {
    let h = agent_typed("shell-launch-not-a-turn");
    pass_hold().await;
    h.chunk(launch_echo());
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the launch line's echo read as a command running"
    );
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert_eq!(h.status_seq(), 0, "the launch wrote a status");
}

#[tokio::test(start_paused = true)]
async fn a_long_command_typed_into_a_plain_shell_still_works() {
    let h = start("shell-long-command", true);
    pass_hold().await;
    h.chunk(launch_echo());
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a plain shell's long echo no longer reads as work"
    );
}

#[tokio::test(start_paused = true)]
async fn a_launched_agent_on_screen_reports_its_own_status() {
    let mut h = agent_typed("shell-launch-agent-shown");
    pass_hold().await;
    h.chunk(launch_echo());
    settle().await;
    for _ in 0..40 {
        h.chunk(permission_frame());
        advance(ms(20)).await;
    }
    assert_ne!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a check inside a burst spotted Claude"
    );
    assert_eq!(h.attentions(), 0);
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the settled dialog did not raise the prompt"
    );
    assert_eq!(h.attentions(), 1, "one Attention on entry");
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the agent's spinner did not set the status"
    );
}

#[tokio::test(start_paused = true)]
async fn a_launch_that_never_shows_an_agent_returns_to_the_classifier() {
    let h = agent_typed("shell-launch-lapses");
    pass_hold().await;
    h.chunk(launch_echo());
    settle().await;
    advance(LAUNCH_HOLD + Duration::from_secs(1)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    h.chunk(vec![b'x'; 400]);
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the classifier did not take the shell back after the launch hold"
    );
}

#[tokio::test(start_paused = true)]
async fn hooks_taking_over_a_launch_report_hook_status() {
    let h = agent_typed("shell-launch-hooks");
    pass_hold().await;
    h.chunk(launch_echo());
    settle().await;
    set_hook_working(&h, 1);
    settle().await;
    assert_eq!(h.status(), SessionStatus::Working, "the hooks' status");
    h.set_record(|record| {
        record.hook_driven = false;
        record.status = SessionStatus::Idle;
        record.last_hook_time = Some(2);
    });
    settle().await;
    assert_eq!(h.status(), SessionStatus::Idle, "the hooks' status");
    h.chunk(vec![b'x'; 400]);
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the hook-reported end held the classifier off"
    );
    advance(HOOK_END_HOLD + Duration::from_secs(1)).await;
    h.chunk(vec![b'x'; 400]);
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the classifier did not take the shell back after the hook end"
    );
}

#[tokio::test(start_paused = true)]
async fn a_hook_reported_agent_end_holds_the_classifier_off() {
    let h = start("shell-hook-end-hold", true);
    pass_hold().await;
    set_hook_working(&h, 1);
    settle().await;
    assert_eq!(h.status(), SessionStatus::Working, "the hooks' status");
    h.set_record(|record| {
        record.hook_driven = false;
        record.status = SessionStatus::Idle;
        record.last_hook_time = Some(2);
    });
    settle().await;
    assert_eq!(h.status(), SessionStatus::Idle, "the hooks' status");
    h.chunk(vec![b'x'; 400]);
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the agent's exit output read as shell work during the hold"
    );
    advance(HOOK_END_HOLD + Duration::from_secs(1)).await;
    h.chunk(vec![b'x'; 400]);
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the classifier did not take the shell back after the hold"
    );
}

#[tokio::test(start_paused = true)]
async fn a_working_record_demotes_after_its_hook_reported_end() {
    let h = start_record(
        "shell-hook-end-demotes",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.set_record(|record| {
        record.hook_driven = false;
        record.last_hook_time = Some(2);
    });
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the hook-reported status"
    );
    advance(SHELL_IDLE_AFTER + ms(100)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a stale Working outlived the idle silence under the hook-end hold"
    );
}

#[tokio::test(start_paused = true)]
async fn the_screen_does_not_promote_during_the_hook_end_hold() {
    let mut record = pwsh_plain_shell();
    record.hook_driven = true;
    record.last_hook_time = Some(1);
    let h = start_record("shell-hook-end-screen", true, record);
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    h.set_record(|record| {
        record.hook_driven = false;
        record.last_hook_time = Some(2);
    });
    settle().await;
    advance(Duration::from_millis(1100)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the agent's frame moved the status"
    );
    assert_eq!(
        promotion(&h),
        (false, None, None, Some("pwsh".to_owned())),
        "the screen's agent sighting promoted the shell during the hook-end hold"
    );
}
