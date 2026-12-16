//! The watcher typing the return to main into a recording PTY while the
//! test plays Claude's TUI: after each key it feeds the captured frame
//! that key brought up.

use super::support::{
    SESSION, advance, frame, main_stamp, ms, pass_hold, scratch_dirs, test_record,
};
use crate::history::test_support::{FakeExit, recording_pty};
use crate::pty::PtyHandle;
use crate::pty_state::{AgentStreams, watch};
use crate::screen::fixture_screen::screen_from;
use crate::screen::rules::rules_for;
use crate::screen::{Screen, SharedScreen};
use crate::session::{SessionEvent, SessionRegistry};
use crate::typing_lane::Holder;
use crate::view_drive::{DRIVE_LIMIT, KEY_WAIT};
use agent_api::{KeyHolder, ViewReading};
use protocol::SessionNoticeKind;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};

const V174: &str = include_str!("../../screen/fixtures/v174-agent-view-heads-up-builtin.txt");
const V175: &str = include_str!("../../screen/fixtures/v175-main-heads-up-panel-keys.txt");
const V176: &str = include_str!("../../screen/fixtures/v176-main-heads-up-box-keys.txt");
const V179: &str =
    include_str!("../../screen/fixtures/v179-agent-view-chat-in-main-draft-builtin.txt");
const V180: &str =
    include_str!("../../screen/fixtures/v180-main-chat-in-main-draft-carried-builtin.txt");

const DOWN: &[u8] = b"\x1b[B";
const UP: &[u8] = b"\x1b[A";
const ENTER: &[u8] = b"\r";

/// v174's mode line, under the box of Sleeper A's view.
const V174_MODE_LINE: &str = "  ⏵⏵ auto mode on (shift+tab to cycle) · ← 3 agents · ↓ to manage";

/// The session's grid: as wide and tall as `screen_from` makes it
/// for the 152 x 72 captures.
const GRID: (u16, u16) = (156, 74);

struct Tui {
    output: mpsc::UnboundedSender<Vec<u8>>,
    input: mpsc::UnboundedReceiver<Vec<u8>>,
    events: broadcast::Receiver<SessionEvent>,
    registry: Arc<SessionRegistry>,
    pty: Arc<PtyHandle>,
    _attention: mpsc::UnboundedReceiver<crate::pty_state::AttentionEvent>,
    _exit: FakeExit,
}

/// An agent session's watcher over a recording PTY, past its
/// starting hold.
async fn start_tui(tag: &str) -> Tui {
    let (pty, input, exit) = recording_pty();
    let mut record = test_record(SESSION);
    record.pty = Some(Arc::clone(&pty));
    let screen: SharedScreen = Arc::new(Mutex::new(Screen::new(GRID.0, GRID.1)));
    record.screen = Some(Arc::clone(&screen));
    let rules = rules_for(&record.agent);
    let registry = SessionRegistry::new(scratch_dirs(tag));
    registry.insert(record);
    let events = registry.subscribe();
    let chat = crate::chat_mirror::ChatMirror::new(
        Arc::clone(&registry),
        crate::live_lines::LiveLines::default(),
        Arc::new(tokio::sync::watch::channel(0usize).0),
    )
    .tap(SESSION, &agent_registry::default_agent());
    let (output, output_rx) = mpsc::unbounded_channel();
    let (attention_tx, attention) = mpsc::unbounded_channel();
    watch(
        &registry,
        SESSION.to_string(),
        AgentStreams {
            output: output_rx,
            screen,
            rules,
            chat,
        },
        attention_tx,
    );
    pass_hold().await;
    Tui {
        output,
        input,
        events,
        registry,
        pty,
        _attention: attention,
        _exit: exit,
    }
}

impl Tui {
    /// Paint `capture` whole and let the watcher read it.
    async fn show(&self, capture: &str) {
        let rows: Vec<&str> = capture.lines().collect();
        self.output
            .send(frame(&rows))
            .expect("watcher still subscribed");
        advance(ms(100)).await;
    }

    /// The keys typed since the last call, one write each.
    fn typed(&mut self) -> Vec<Vec<u8>> {
        let mut keys = Vec::new();
        while let Ok(key) = self.input.try_recv() {
            keys.push(key);
        }
        keys
    }

    fn notices(&mut self) -> Vec<SessionNoticeKind> {
        let mut notices = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            if let SessionEvent::Notice { session_id, notice } = event {
                assert_eq!(session_id, SESSION);
                notices.push(notice);
            }
        }
        notices
    }
}

fn view_of(capture: &str) -> ViewReading {
    crate::screen::dialogs::read_view(&agent_registry::default_agent(), &screen_from(capture))
        .expect("Claude's plugin reads views")
}

/// `capture` with `from` replaced by `to`, which must be in it.
fn edited(capture: &str, from: &str, to: &str) -> String {
    assert!(capture.contains(from), "the capture shows {from:?}");
    capture.replacen(from, to, 1)
}

/// Built from v174: the Down that left Sleeper A's box has the
/// panel holding the keys with its cursor on `main`, the agent still
/// in view. No capture shows this frame.
fn v174_panel_on_main() -> String {
    let panel = edited(V174, V174_MODE_LINE, "  ↑/↓ to select · Enter to view");
    let built = edited(&panel, "  ◯ main", "❯ ◯ main");
    let view = view_of(&built);
    assert_eq!(
        (
            view.key_holder,
            view.panel_cursor,
            view.agent_in_view.as_deref()
        ),
        (KeyHolder::Panel, Some(0), Some("Sleeper A")),
        "the built frame reads as meant"
    );
    built
}

#[tokio::test(start_paused = true)]
async fn a_heads_up_in_an_agents_view_returns_to_main_once() {
    let mut tui = start_tui("view-heads-up").await;
    tui.show(V174).await;
    assert_eq!(tui.typed(), [DOWN], "Down to the panel");
    tui.show(&v174_panel_on_main()).await;
    assert_eq!(tui.typed(), [ENTER], "Enter on main");
    tui.show(V175).await;
    assert_eq!(tui.typed(), [UP], "Up to the box");
    tui.show(V176).await;
    assert!(tui.typed().is_empty(), "main is in view");
    tui.show(V176).await;
    advance(KEY_WAIT * 2).await;
    assert!(tui.typed().is_empty(), "nothing more for the same notice");
    assert_eq!(tui.notices(), [], "no notice");
}

#[tokio::test(start_paused = true)]
async fn the_watcher_skips_its_view_return_while_another_holds_the_lane() {
    let mut tui = start_tui("view-lane-held").await;
    let turn = tui
        .pty
        .typing()
        .try_take(Holder::ChatSend)
        .expect("the lane is free");
    tui.show(V174).await;
    advance(KEY_WAIT).await;
    assert!(tui.typed().is_empty(), "no key while a send holds the lane");
    drop(turn);
    advance(ms(600)).await;
    assert_eq!(
        tui.typed(),
        [DOWN],
        "the next reading after the lane is free returns to main"
    );
    assert_eq!(tui.pty.typing().holder(), Some(Holder::ViewReturn));
}

#[tokio::test(start_paused = true)]
async fn the_watcher_releases_the_lane_when_idle() {
    let mut tui = start_tui("view-lane-idle").await;
    tui.show(V174).await;
    assert_eq!(tui.typed(), [DOWN], "Down to the panel");
    assert_eq!(
        tui.pty.typing().holder(),
        Some(Holder::ViewReturn),
        "the switch holds the lane between its keys"
    );
    tui.show(&v174_panel_on_main()).await;
    assert_eq!(tui.typed(), [ENTER], "Enter on main");
    tui.show(V175).await;
    assert_eq!(tui.typed(), [UP], "Up to the box");
    tui.show(V176).await;
    assert!(tui.typed().is_empty(), "main is in view");
    assert_eq!(
        tui.pty.typing().holder(),
        None,
        "the lane is given back once main is in view"
    );
}

#[tokio::test(start_paused = true)]
async fn the_watcher_drops_a_lane_held_too_long() {
    let mut tui = start_tui("view-lane-too-long").await;
    tui.show(V174).await;
    assert_eq!(tui.typed(), [DOWN], "Down to the panel");
    // Output that never settles: the switch never reads again, and
    // keeps the lane until its ceiling.
    let ceiling = DRIVE_LIMIT * 2 + KEY_WAIT;
    let step = ms(30);
    let mut held = Duration::ZERO;
    while held < ceiling.saturating_sub(Duration::from_secs(1)) {
        tui.output
            .send(b"\x1b[0m".to_vec())
            .expect("watcher still subscribed");
        advance(step).await;
        held += step;
    }
    assert_eq!(
        tui.pty.typing().holder(),
        Some(Holder::ViewReturn),
        "the lane is still held short of the ceiling"
    );
    while held < ceiling + Duration::from_secs(1) {
        tui.output
            .send(b"\x1b[0m".to_vec())
            .expect("watcher still subscribed");
        advance(step).await;
        held += step;
    }
    assert_eq!(
        tui.pty.typing().holder(),
        None,
        "the lane is given back past the ceiling"
    );
    assert!(tui.typed().is_empty(), "no key while the output runs on");
}

#[tokio::test(start_paused = true)]
async fn the_read_after_a_key_survives_an_earlier_check() {
    let mut tui = start_tui("view-key-read").await;
    tui.show(V174).await;
    assert_eq!(tui.typed(), [DOWN], "Down to the panel");
    // Another writer moves the record: the watcher holds, then checks
    // the unchanged frame before KEY_WAIT has passed.
    tui.registry.update(SESSION, main_stamp);
    pass_hold().await;
    assert!(
        tui.typed().is_empty(),
        "the frame the key was pressed on is not read again yet"
    );
    advance(KEY_WAIT).await;
    assert_eq!(
        tui.typed(),
        [DOWN],
        "the read at KEY_WAIT, with no output, takes the drive's next key"
    );
}

#[tokio::test(start_paused = true)]
async fn no_return_with_main_in_view() {
    let mut tui = start_tui("view-main").await;
    tui.show(V176).await;
    advance(KEY_WAIT * 2).await;
    assert!(tui.typed().is_empty(), "the notice is already in main");
}

#[tokio::test(start_paused = true)]
async fn a_held_stash_with_a_draft_does_not_switch() {
    // Built from v174: no capture shows a draft in an agent's box
    // with `› stashed` held, as v181 shows it in main.
    let with_draft = edited(
        V174,
        "❯\u{a0}Message @general-purpose…",
        "❯ my draft for the sleeper",
    );
    let held = edited(
        &with_draft,
        V174_MODE_LINE,
        &format!("{V174_MODE_LINE:<143}› stashed"),
    );
    let view = view_of(&held);
    assert!(
        view.stashed
            && view.box_first_line.as_deref() == Some("my draft for the sleeper")
            && view.agent_in_view.as_deref() == Some("Sleeper A"),
        "the built frame reads as meant: {view:?}"
    );
    let mut tui = start_tui("view-stash-held").await;
    tui.show(&held).await;
    advance(KEY_WAIT * 2).await;
    assert!(tui.typed().is_empty(), "no key, not even the stash");
    assert_eq!(tui.notices(), [SessionNoticeKind::WaitingInMain]);
}

#[tokio::test(start_paused = true)]
async fn the_notices_own_draft_is_carried_unstashed() {
    let mut tui = start_tui("view-note-draft").await;
    tui.show(V179).await;
    assert_eq!(tui.typed(), [DOWN], "Down first, with no stash before it");
    // Built from v179 and v180: the panel on `main` with the note
    // still in Sleeper A's view, and main with the box holding the
    // keys again. No capture shows either.
    let panel = edited(
        V179,
        "  ⏵⏵ auto mode on (shift+tab to cycle)\n",
        "  ↑/↓ to select · Enter to view\n",
    );
    tui.show(&edited(&panel, "  ◯ main", "❯ ◯ main")).await;
    assert_eq!(tui.typed(), [ENTER]);
    tui.show(V180).await;
    assert_eq!(tui.typed(), [UP]);
    let box_keys = edited(
        V180,
        "  ↑/↓ to select\n",
        "  ⏵⏵ auto mode on (shift+tab to cycle)\n",
    );
    tui.show(&edited(&box_keys, "❯ ● main", "  ● main")).await;
    advance(KEY_WAIT * 2).await;
    assert!(
        tui.typed().is_empty(),
        "main is in view with the note in its box"
    );
    assert_eq!(tui.notices(), [], "no notice");
}
