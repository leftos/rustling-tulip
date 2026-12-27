//! The harness, hook payloads and screen frames the status tests share.

use crate::paths::Dirs;
use crate::pty_state::{
    AgentStreams, FOREIGN_WRITE_HOLD, SHELL_IDLE_AFTER, ShellLaunch, ShellStreams, watch,
    watch_plain_shell,
};
use crate::screen::rules::{CompiledRules, rules_for};
use crate::screen::{Screen, SharedScreen};
use crate::session::{PromptOwner, SessionRecord, SessionRegistry};
use chrono::Utc;
use protocol::{
    AppearanceOverrides, SessionKind, SessionMetrics, SessionMode, SessionRole, SessionStatus,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};

/// A `MakeWriter` that keeps what a subscriber formats, for the
/// `status_trace` tests.
#[derive(Clone, Default)]
pub(super) struct LogCapture(Arc<Mutex<Vec<u8>>>);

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
    pub(super) fn text(&self) -> String {
        let bytes = self.0.lock().expect("the log buffer is not poisoned");
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// The subscriber a `status_trace` test captures with, filtered as the
/// Detailed logging switch raises it.
pub(super) fn status_trace_subscriber(
    capture: LogCapture,
) -> impl tracing::Subscriber + Send + Sync {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("status_trace=debug"))
        .with_ansi(false)
        .with_writer(capture)
        .finish()
}

/// Cadence of the slowest TUI element the watcher must ride through
/// without demoting: an elapsed-time counter repainting once a second.
const HEARTBEAT: Duration = Duration::from_secs(1);

pub(super) fn scratch_dirs(tag: &str) -> Dirs {
    let root = std::env::temp_dir().join(format!("rt-pty-state-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create scratch dir");
    Dirs {
        config: root.clone(),
        state_file: root.join("state.json"),
        handshake_file: root.join("daemon.json"),
        remote_config_file: root.join("remote.json"),
        sessions_dir: root.join("sessions"),
        worktrees_dir: root.join("worktrees"),
        binaries_dir: root.join("binaries"),
        bin_templates: None,
    }
}

pub(super) fn test_record(id: &str) -> SessionRecord {
    SessionRecord {
        subagents: Vec::new(),
        dispatch_links: crate::dispatch_runs::DispatchLinks::default(),
        id: id.to_string(),
        label: id.to_string(),
        default_label: id.to_string(),
        user_label: None,
        role: SessionRole::Normal,
        kind: SessionKind::Standalone,
        members: Vec::new(),
        mode: SessionMode::Interactive,
        started_at: Utc::now(),
        status: SessionStatus::Idle,
        status_since: Some(Utc::now()),
        status_seq: 0,
        exit_code: None,
        metrics: SessionMetrics::default(),
        recent_actions: Vec::new(),
        pty: None,
        headless: None,
        headless_stopping: None,
        workspace_id: None,
        agent: agent_registry::default_agent(),
        terminal_title: None,
        program_name: None,
        current_cwd: None,
        appearance: AppearanceOverrides::default(),
        spawn_config: None,
        is_abandoned: false,
        is_inactive: false,
        worktree_paths: Vec::new(),
        last_prompt: None,
        input_notifier: None,
        screen: None,
        scrollback_snapshot_req: None,
        spawn_origin: None,
        conversation_id: None,
        background_copies: Vec::new(),
        fork_origin: None,
        agent_folder: None,
        pending_input: None,
        last_hook_time: None,
        main_hook_time: None,
        pending_owner: crate::session::PromptOwner::Main,
        pending_raise: None,
        hook_driven: false,
        pin_handoff: false,
        turn_unconfirmed: false,
        background: false,
        turn_end: None,
        last_assistant_message: None,
        summary: None,
        busy_excluded: false,
        agent_in_shell: false,
        shell_label: None,
        agent_exit_announced: false,
        applied_size: None,
        size_client: None,
        work: crate::background_work::BackgroundWork::default(),
        hook_agent: None,
        hook_options: protocol::OptionValues::new(),
        resumed_from: Vec::new(),
        announced: false,
        held_events: Vec::new(),
        listed_at: None,
        chat_answers: 0,
    }
}

pub(super) struct Harness {
    pub(super) registry: Arc<SessionRegistry>,
    /// The session's output: the watcher reads its lossless tap, and a
    /// test may subscribe a title watcher to its broadcast.
    pub(super) output: crate::pty::PtyOutput,
    /// A plain shell watcher's input pulses; holding it keeps the channel
    /// open.
    pub(super) input: mpsc::UnboundedSender<usize>,
    /// Keeps the input channel open when the watcher does not read it.
    _input: Option<mpsc::UnboundedReceiver<usize>>,
    attention: mpsc::UnboundedReceiver<crate::pty_state::AttentionEvent>,
    /// The grid an agent session's watcher feeds and reads.
    pub(super) screen: SharedScreen,
    /// The chat mirror the watcher's tap feeds.
    chat: crate::chat_mirror::ChatMirror,
}

pub(super) const SESSION: &str = "s1";

/// The grid the harness feeds: wide enough for the fixture rows.
pub(super) const COLS: u16 = 140;
pub(super) const ROWS: u16 = 40;

pub(super) fn start(tag: &str, plain_shell: bool) -> Harness {
    start_from(tag, plain_shell, SessionStatus::Idle)
}

/// Start a watcher over a record that already carries `initial`, the way a
/// session reattached from its sidecar does.
pub(super) fn start_from(tag: &str, plain_shell: bool, initial: SessionStatus) -> Harness {
    let mut record = test_record(SESSION);
    record.status = initial;
    start_record(tag, plain_shell, record)
}

/// Start a watcher over `record` as the session's spawn or reattach left
/// it.
pub(super) fn start_record(tag: &str, plain_shell: bool, record: SessionRecord) -> Harness {
    let rules = rules_for(&record.agent);
    start_in(scratch_dirs(tag), plain_shell, record, rules)
}

/// [`start_record`] over a registry in `dirs`, so a test can put a
/// sidecar there first, with the screen rules `rules`. The record carries
/// the grid its watcher feeds.
pub(super) fn start_in(
    dirs: Dirs,
    plain_shell: bool,
    record: SessionRecord,
    rules: Arc<CompiledRules>,
) -> Harness {
    start_launching_in(dirs, plain_shell, record, rules, ShellLaunch::Plain)
}

/// [`start_record`] for a plain shell the spawn did `launch` to.
pub(super) fn start_record_launching(
    tag: &str,
    record: SessionRecord,
    launch: ShellLaunch,
) -> Harness {
    let rules = rules_for(&record.agent);
    start_launching_in(scratch_dirs(tag), true, record, rules, launch)
}

/// [`start_in`] with the plain shell's launch kind `launch`.
fn start_launching_in(
    dirs: Dirs,
    plain_shell: bool,
    mut record: SessionRecord,
    rules: Arc<CompiledRules>,
    launch: ShellLaunch,
) -> Harness {
    let initial = record.status;
    let screen: SharedScreen = Arc::new(Mutex::new(Screen::new(COLS, ROWS)));
    record.screen = Some(Arc::clone(&screen));
    let registry = SessionRegistry::new(dirs);
    registry.insert(record);
    let mirror = crate::chat_mirror::ChatMirror::new(
        Arc::clone(&registry),
        crate::live_lines::LiveLines::default(),
        Arc::new(tokio::sync::watch::channel(0usize).0),
    );
    let chat = mirror.tap(SESSION, &agent_registry::default_agent());
    let output = crate::pty::PtyProducer::channel(64).0.output();
    let output_rx = output.subscribe_lossless();
    let (input, input_rx) = mpsc::unbounded_channel();
    let (attention_tx, attention_rx) = mpsc::unbounded_channel();
    let unread_input = if plain_shell {
        watch_plain_shell(
            &registry,
            SESSION.to_string(),
            ShellStreams {
                output: output_rx,
                input_pulses: input_rx,
                screen: Arc::clone(&screen),
                rules,
                chat,
            },
            attention_tx,
            initial,
            launch,
        );
        None
    } else {
        watch(
            &registry,
            SESSION.to_string(),
            AgentStreams {
                output: output_rx,
                screen: Arc::clone(&screen),
                rules,
                chat,
            },
            attention_tx,
        );
        Some(input_rx)
    };
    Harness {
        registry,
        output,
        input,
        _input: unread_input,
        attention: attention_rx,
        screen,
        chat: mirror,
    }
}

impl Harness {
    /// Load the session's chat as a client does; the receiver keeps the
    /// loader's outbox open.
    pub(super) fn load_chat(&self) -> mpsc::UnboundedReceiver<protocol::DaemonMessage> {
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        self.chat
            .load(SESSION, None, 1, &out_tx)
            .expect("the chat loads");
        out_rx
    }

    /// Whether the loaded chat shows a prompt card.
    pub(super) fn chat_shows_prompt(&self) -> bool {
        self.chat.current_prompt(SESSION).is_some()
    }

    /// Draw `bytes` on the grid with no output event: a frame whose
    /// output has already settled, which no check has read yet.
    pub(super) fn draw_quietly(&self, bytes: &[u8]) {
        self.screen.lock().expect("grid lock").feed(bytes);
    }

    pub(super) fn status(&self) -> SessionStatus {
        let rec = self.registry.get(SESSION).expect("session registered");
        let guard = rec.lock().expect("record lock");
        guard.status
    }

    /// Change the record without the registry's `Updated` broadcast: the
    /// window a registry update leaves between its record write and its
    /// event, while it syncs the sidecar.
    pub(super) fn set_record_unbroadcast(&self, f: impl FnOnce(&mut SessionRecord)) {
        let rec = self.registry.get(SESSION).expect("session registered");
        f(&mut rec.lock().expect("record lock"));
    }

    pub(super) fn hook_driven(&self) -> bool {
        let rec = self.registry.get(SESSION).expect("session registered");
        let guard = rec.lock().expect("record lock");
        guard.hook_driven
    }

    /// Emit one elapsed-time title repaint, e.g. `ESC ] 0 ; ⠋ 3s BEL`.
    pub(super) fn heartbeat(&self, tick: u32) {
        let frame = format!("\x1b]0;\u{280b} {tick}s\x07");
        self.chunk(frame.into_bytes());
    }

    /// Change the session record the way a hook event does while the
    /// watcher is parked.
    pub(super) fn set_record(&self, f: impl FnOnce(&mut SessionRecord)) {
        self.registry.update(SESSION, f);
    }

    /// Send one chunk of PTY output.
    pub(super) fn chunk(&self, bytes: Vec<u8>) {
        let taken = self.output.send_to_watchers(bytes);
        assert!(taken > 0, "watcher still subscribed");
    }

    /// How many `Attention` events the watcher raised since the last call.
    pub(super) fn attentions(&mut self) -> usize {
        let mut count = 0;
        while self.attention.try_recv().is_ok() {
            count += 1;
        }
        count
    }

    pub(super) fn background(&self) -> bool {
        let rec = self.registry.get(SESSION).expect("session registered");
        rec.lock().expect("record lock").background
    }
}

/// Let the spawned watcher task run until it has nothing left to poll,
/// without advancing the paused clock.
pub(super) async fn settle() {
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

/// Move the paused clock on by `by`, firing every timer due on the way,
/// then let the watcher run.
pub(super) async fn advance(by: Duration) {
    tokio::time::sleep(by).await;
    settle().await;
}

/// Move the paused clock past the hold the watcher starts with, or the
/// one a foreign write began.
pub(super) async fn pass_hold() {
    settle().await;
    advance(FOREIGN_WRITE_HOLD + Duration::from_millis(1)).await;
}

pub(super) fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A full repaint: home, clear, then `rows` top to bottom.
pub(super) fn frame(rows: &[&str]) -> Vec<u8> {
    format!("\x1b[H\x1b[2J{}", rows.join("\r\n")).into_bytes()
}

/// A solid rule as wide as the fixtures' prompt box.
pub(super) fn rule() -> String {
    "─".repeat(134)
}

/// The status rows under the idle prompt box of `v03-ready.txt`.
const READY_FOOTER: [&str; 2] = [
    concat!(
        "  sub: 5h  33% (4h07m) · 7d  84% / F   0% (5d16h)  |  ds: $  17.40  |  X: 252G free",
        "  |  Opus 5.5  |  master  |  C:\\Users\\lefto\\AppD…"
    ),
    "  ⏵⏵ auto mode on (shift+tab to cycle) · ← 2 agents",
];

/// The spinner row of `v71-agents-running.txt`.
pub(super) const SPINNER_ROW: &str = "· Cooking… (21s · ↓ 1.1k tokens)";

/// The row an Esc interrupt paints above the prompt box.
pub(super) const INTERRUPT_ROW: &str = "  ⎿  Interrupted · What should Claude do instead?";

/// The spinner a turn keeps up while its `Stop` hooks run
/// (`claude--v2302-turn-ending-stop-hooks--w119.txt`).
pub(super) const STOP_HOOKS_ROW: &str =
    "✢ Simmering… (running Stop hooks… 0/2 · 5s · ↓ 621 tokens)";

/// The same spinner while `PreToolUse` hooks run.
pub(super) const PRE_TOOL_HOOKS_ROW: &str =
    "✢ Simmering… (running PreToolUse hooks… · 5s · ↓ 621 tokens)";

/// The prompt box of `v03-ready.txt` with `above` over it and `footer`
/// under it.
pub(super) fn box_frame(above: &[&str], footer: &[&str]) -> Vec<u8> {
    let rule = rule();
    let mut rows: Vec<&str> = above.to_vec();
    rows.extend([
        rule.as_str(),
        "❯ Try \"fix typecheck errors\"",
        rule.as_str(),
    ]);
    rows.extend(footer);
    frame(&rows)
}

/// The idle prompt box of `v03-ready.txt` with `above` over it.
pub(super) fn idle_frame(above: &[&str]) -> Vec<u8> {
    box_frame(above, &READY_FOOTER)
}

/// The Bash permission dialog of `c23-perm-bash.txt`.
pub(super) fn permission_frame() -> Vec<u8> {
    let rule = "─".repeat(135);
    let dashes = "╌".repeat(135);
    frame(&[
        "$ … Print the product of 6 and 7",
        "    Bash(python -c \"print(6*7)\")",
        "",
        rule.as_str(),
        " Bash command",
        " Print the product of 6 and 7",
        dashes.as_str(),
        " python -c \"print(6*7)\"",
        dashes.as_str(),
        " This command requires approval",
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. Yes, and don’t ask again for: python *",
        "   3. Yes, and switch to auto mode · auto mode handles these prompts for you",
        "   4. No",
        "",
        " Esc to cancel · Tab to amend",
    ])
}

/// The `AskUserQuestion` dialog of `c31-ask-q1.txt`.
pub(super) fn question_frame() -> Vec<u8> {
    let rule = format!("  {}", "─".repeat(133));
    frame(&[
        "• …",
        rule.as_str(),
        "  ──",
        "  ←  ☐ Next fn  ☐ Tests  ☐ Style  ✔ Submit  →",
        "",
        "  Which function should be added to calc.py next?",
        "",
        "  ❯ 1. sub",
        "       Subtraction: returns a - b.",
        "    2. div",
        "       Division: returns a / b, which needs a decision on division by zero.",
        "    3. pow",
        "       Exponentiation: returns a ** b.",
        "    4. Type something.",
        rule.as_str(),
        "  ──",
        "    5. Chat about this",
        "",
        "  Enter to select · Tab/Arrow keys to navigate · Esc to cancel",
    ])
}

/// The detailed-transcript overlay of `v96-ctrl-o.txt`.
pub(super) fn transcript_overlay_frame() -> Vec<u8> {
    let rule = "─".repeat(135);
    frame(&[
        "  The plant world sorts fruit quite differently from the kitchen.",
        "",
        "✻ Brewed for 26s · done 5:34 PM",
        "",
        rule.as_str(),
        concat!(
            "  Showing detailed transcript · ctrl+o to toggle · ↑↓ scroll",
            " · v to open in notepad · ? for shortcuts          verbose"
        ),
    ])
}

/// A finished turn with a background shell still running
/// (`claude--idle-background-shell.txt`).
pub(super) fn background_shell_frame() -> Vec<u8> {
    box_frame(
        &["● ok", "", "✻ Churned for 6s · done 8:01 PM"],
        &["  ⏵⏵ bypass permissions on · 1 shell · ← for agents · ↓ to manage"],
    )
}

/// An idle box over launched subagents, with their panel under it
/// (`claude--v2302-working-agents-panel--w119.txt`).
pub(super) fn subagent_panel_frame() -> Vec<u8> {
    box_frame(
        &[
            "● 2 background agents launched (↓ to manage)",
            "   ├ Write 150 animals list A",
            "   └ Write 150 animals list B",
            "",
            "● Running 2 agents…",
        ],
        &[
            "  ⏸ manual mode on · ← 11 agents",
            "",
            "  ● main",
            "  ◯ general-purpose  Write 150 animals list A                   3s · ↑ 188 tokens",
            "  ◯ general-purpose  Write 150 animals list B                    1s · ↑ 50 tokens",
        ],
    )
}

/// Move both hook stamps to 2, the way a main agent's hook event does.
pub(super) fn main_stamp(record: &mut SessionRecord) {
    record.last_hook_time = Some(2);
    record.main_hook_time = Some(2);
}

/// A record whose hooks report `status` at hook stamp 1.
pub(super) fn hook_record(status: SessionStatus) -> SessionRecord {
    let mut record = test_record(SESSION);
    record.status = status;
    record.hook_driven = true;
    record.last_hook_time = Some(1);
    record
}

pub(super) async fn assert_heartbeat_holds_working(h: &Harness) {
    for tick in 0..5 {
        h.heartbeat(tick);
        settle().await;
        assert_eq!(h.status(), SessionStatus::Working, "tick {tick} promoted");
        tokio::time::sleep(HEARTBEAT).await;
        settle().await;
        assert_eq!(
            h.status(),
            SessionStatus::Working,
            "tick {tick}: demoted to idle between once-a-second repaints"
        );
    }
    tokio::time::sleep(SHELL_IDLE_AFTER + Duration::from_millis(50)).await;
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "silence past SHELL_IDLE_AFTER"
    );
}

/// Mark the record hook-driven `Working` at hook stamp `stamp`, the way a
/// hook event does.
pub(super) fn set_hook_working(h: &Harness, stamp: u128) {
    h.set_record(|record| {
        record.hook_driven = true;
        record.status = SessionStatus::Working;
        record.last_hook_time = Some(stamp);
    });
}

/// The OSC title of a turn that runs.
pub(super) const WORKING_TITLE: &str = "\x1b]0;◐ Fixing tests\x07";

/// `bytes` under the OSC `title`.
pub(super) fn under_title(title: &str, bytes: Vec<u8>) -> Vec<u8> {
    let mut frame = title.as_bytes().to_vec();
    frame.extend(bytes);
    frame
}

/// The shell's own prompt back after `claude` has ended: no Claude row.
pub(super) fn shell_prompt_frame() -> Vec<u8> {
    frame(&[
        "PS C:\\work> dir",
        "",
        "    Directory: C:\\work",
        "",
        "PS C:\\work> ",
    ])
}

/// A command's output in a shell, enough for the shell classifier to read
/// as work.
pub(super) fn shell_output() -> Vec<u8> {
    let rows: Vec<String> = (0..12)
        .map(|n| format!("-a---          10/22/2026  9:{n:02} AM           {n}042 file{n}.txt"))
        .collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    frame(&rows)
}

/// The prompt row a shell prints under the last frame of a `claude` that
/// was killed: nothing erases that frame.
pub(super) const PROMPT_ROW: &[u8] = b"\r\nPS C:\\work> ";

/// The `AgentExited` events `events` holds now.
pub(super) fn agent_exits(events: &mut broadcast::Receiver<crate::session::SessionEvent>) -> usize {
    let mut count = 0;
    while let Ok(event) = events.try_recv() {
        if matches!(event, crate::session::SessionEvent::AgentExited { .. }) {
            count += 1;
        }
    }
    count
}

/// The record's promotion fields: agent in shell, shell label, hook
/// agent and program name.
pub(super) fn promotion(
    h: &Harness,
) -> (
    bool,
    Option<String>,
    Option<protocol::AgentId>,
    Option<String>,
) {
    let rec = h.registry.get(SESSION).expect("session registered");
    let guard = rec.lock().expect("record lock");
    (
        guard.agent_in_shell,
        guard.shell_label.clone(),
        guard.hook_agent.clone(),
        guard.program_name.clone(),
    )
}

/// Whether the discovery holds a waiter for the harness's session.
pub(super) fn waiting(h: &Harness) -> bool {
    h.registry.discovery().waiter(SESSION).is_some()
}

/// The record's terminal title.
pub(super) fn terminal_title(h: &Harness) -> Option<String> {
    let rec = h.registry.get(SESSION).expect("session registered");
    let guard = rec.lock().expect("record lock");
    guard.terminal_title.clone()
}

/// Feed `chunks` to the watcher in one burst it cannot run inside, then a
/// reference grid of the harness's size; answers the watcher's grid and
/// the reference as `(rows, fed)`.
pub(super) async fn burst(
    chunks: &[Vec<u8>],
    tag: &str,
) -> ((Vec<String>, u64), (Vec<String>, u64)) {
    let h = start(tag, false);
    settle().await;
    for chunk in chunks {
        h.chunk(chunk.clone());
    }
    settle().await;
    let mut reference = Screen::new(COLS, ROWS);
    for chunk in chunks {
        reference.feed(chunk);
    }
    let grid = h.screen.lock().expect("grid lock");
    (
        (grid.rows(), grid.fed()),
        (reference.rows(), reference.fed()),
    )
}

/// A record reattached `AwaitingInput` with its pending prompt, which
/// hooks no longer drive until their next event.
pub(super) fn restored_prompt_record() -> SessionRecord {
    let mut record = test_record(SESSION);
    record.status = SessionStatus::AwaitingInput;
    record.pending_input = Some(protocol::PendingInput::Permission {
        tool_name: "Bash".to_owned(),
        summary: "cargo build".to_owned(),
    });
    record
}

pub(super) fn pending_input(h: &Harness) -> Option<protocol::PendingInput> {
    let rec = h.registry.get(SESSION).expect("session registered");
    rec.lock().expect("record lock").pending_input.clone()
}

/// The status record `id`'s registry holds, failing when it is gone.
pub(super) fn status_in(registry: &SessionRegistry) -> SessionStatus {
    let record = registry.get(SESSION).expect("session registered");
    record.lock().expect("record lock").status
}

/// A main-agent `Stop` reporting a running shell when `background`.
pub(super) fn main_stop(background: bool) -> serde_json::Value {
    let tasks = if background {
        serde_json::json!([{"id": "b1", "type": "shell", "status": "running"}])
    } else {
        serde_json::json!([])
    };
    serde_json::json!({
        "hook_event_name": "Stop",
        "last_assistant_message": "done",
        "background_tasks": tasks,
        "session_crons": [],
    })
}

/// A subagent's tool call.
pub(super) fn subagent_tool() -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "PostToolUse",
        "agent_id": "a0123456789abcdef",
        "agent_type": "Explore",
        "tool_name": "Read",
    })
}

impl Harness {
    /// Apply the hook `body` at hook time `time`, as the hook route does.
    pub(super) fn hook(&self, time: u128, body: &serde_json::Value) {
        let report = agent_registry::plugin(&agent_registry::default_agent())
            .expect("Claude is registered")
            .map_hook_event(body, None)
            .expect("the payload maps to a report");
        self.set_record(|record| {
            crate::hook_status::apply_to_record(record, Some(time), &report);
        });
    }

    pub(super) fn holds_turn_end(&self) -> bool {
        let rec = self.registry.get(SESSION).expect("session registered");
        rec.lock().expect("record lock").turn_end.is_some()
    }

    /// How many status changes the record has seen.
    pub(super) fn status_seq(&self) -> u64 {
        let rec = self.registry.get(SESSION).expect("session registered");
        rec.lock().expect("record lock").status_seq
    }
}

/// The statuses and background flags `events` carried for the session,
/// in order.
pub(super) fn updates(
    events: &mut broadcast::Receiver<crate::session::SessionEvent>,
) -> Vec<(SessionStatus, bool)> {
    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let crate::session::SessionEvent::Updated(snapshot, _) = event {
            seen.push((snapshot.status, snapshot.background));
        }
    }
    seen
}

/// A main agent's tool call.
pub(super) fn main_tool() -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Read",
    })
}

pub(super) fn status_since(h: &Harness) -> Option<chrono::DateTime<Utc>> {
    let rec = h.registry.get(SESSION).expect("session registered");
    rec.lock().expect("record lock").status_since
}

pub(super) const SUBAGENT_IN_VIEW: &str =
    include_str!("../../screen/fixtures/v2318-agent-view-subagent-running.txt");

pub(super) fn capture_frame(capture: &str) -> Vec<u8> {
    let rows: Vec<&str> = capture.lines().collect();
    frame(&rows)
}

/// `SUBAGENT_IN_VIEW` with an `AskUserQuestion` dialog in the box: the
/// dialog block from `c31-ask-q1.txt` (its rule, the question tab, the
/// question and its options, its rule and key row), then the rule the
/// agent in view rides on.
pub(super) fn subagent_view_with_a_question() -> Vec<u8> {
    let dialog: Vec<&str> = include_str!("../../screen/fixtures/c31-ask-q1.txt")
        .lines()
        .collect();
    let tab = dialog
        .iter()
        .position(|row| row.trim_start().starts_with("←  ☐"))
        .expect("the capture draws the question's tabs");
    let keys = dialog
        .iter()
        .position(|row| row.trim_start().starts_with("Enter to select"))
        .expect("the capture draws the question's keys");
    let mut rows: Vec<&str> = SUBAGENT_IN_VIEW.lines().take(17).collect();
    rows.extend(&dialog[tab - 2..=keys]);
    rows.push(
        SUBAGENT_IN_VIEW
            .lines()
            .find(|row| row.trim_matches('─').trim() == "Agent C sleep")
            .expect("the view labels the rule with the agent in view"),
    );
    frame(&rows)
}

/// `SUBAGENT_IN_VIEW` with another agent's name on its rule.
pub(super) fn another_subagent_in_view() -> Vec<u8> {
    capture_frame(&SUBAGENT_IN_VIEW.replace("Agent C sleep", "Agent D sleep"))
}

/// [`start_on_a_subagents_dialog`] from `record`.
pub(super) async fn start_on_a_subagents_dialog_from(tag: &str, record: SessionRecord) -> Harness {
    let h = start_record(tag, false, record);
    pass_hold().await;
    h.chunk(subagent_view_with_a_question());
    advance(Duration::from_secs(2)).await;
    h
}

/// A hook-driven record in `AwaitingInput` with its prompt pending.
pub(super) fn pending_record() -> SessionRecord {
    let mut record = hook_record(SessionStatus::AwaitingInput);
    record.pending_input = Some(protocol::PendingInput::Other {
        message: "approve?".to_owned(),
    });
    record
}

/// [`pending_record`] whose prompt a subagent's hook raised.
pub(super) fn subagent_pending_record() -> SessionRecord {
    let mut record = pending_record();
    record.pending_owner = PromptOwner::Subagent;
    record
}

/// Whether the record still holds a pending prompt.
pub(super) fn has_pending(h: &Harness) -> bool {
    let rec = h.registry.get(SESSION).expect("session registered");
    rec.lock().expect("record lock").pending_input.is_some()
}

/// A subagent's `PermissionRequest` hook payload.
pub(super) fn subagent_permission_request() -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "PermissionRequest",
        "agent_id": "a0123456789abcdef",
        "tool_name": "Write",
        "tool_input": {"file_path": "notes.txt"},
    })
}

/// Main's own permission request, for `permission_frame`'s command.
pub(super) fn main_permission_request() -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "PermissionRequest",
        "tool_name": "Bash",
        "tool_input": {"command": "python -c \"print(6*7)\""},
    })
}

/// The `permission_prompt` notification, with no `agent_id`.
pub(super) fn label_less_notification() -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "Notification",
        "notification_type": "permission_prompt",
        "message": "Claude needs your permission",
    })
}

/// Whose the record's pending prompt is.
pub(super) fn pending_owner(h: &Harness) -> PromptOwner {
    let rec = h.registry.get(SESSION).expect("session registered");
    rec.lock().expect("record lock").pending_owner
}

/// [`subagent_view_with_a_question`] in another subagent's view.
pub(super) fn another_subagent_view_with_a_question() -> Vec<u8> {
    String::from_utf8(subagent_view_with_a_question())
        .expect("the frame is text")
        .replace("Agent C sleep", "Agent D sleep")
        .into_bytes()
}
