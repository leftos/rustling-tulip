//! Tests of the queue reader on captures of both looks.

use agent_api::{QueueReading, QueuedItem};

use super::support::{boxed, permission};
use crate::dialogs::read_queue;

/// One capture's rows, and which of them have a background of their own.
#[derive(Clone)]
struct Frame {
    rows: Vec<String>,
    filled: Vec<bool>,
}

impl Frame {
    fn new(text: &str, filled: &str) -> Self {
        let frame = Self {
            rows: text.lines().map(|row| row.trim_end().to_owned()).collect(),
            filled: filled.trim().chars().map(|mark| mark == '#').collect(),
        };
        assert_eq!(frame.rows.len(), frame.filled.len(), "one mark per row");
        frame
    }

    /// `rows` with no background on any.
    fn plain(rows: Vec<String>) -> Self {
        let filled = vec![false; rows.len()];
        Self { rows, filled }
    }

    /// The frame an older Claude Code draws, with no `Queued ·` row.
    fn without_hint(mut self) -> Self {
        let hint = self
            .rows
            .iter()
            .rposition(|row| row.starts_with("  ⎿  Queued · "))
            .expect("the capture shows the hint");
        self.rows[hint].clear();
        self
    }

    /// The frame with `from` replaced by `to` on the one row that holds it.
    fn edited(mut self, from: &str, to: &str) -> Self {
        let holding: Vec<&mut String> = self
            .rows
            .iter_mut()
            .filter(|row| row.contains(from))
            .collect();
        assert_eq!(holding.len(), 1, "one row holds {from:?}");
        for row in holding {
            *row = row.replace(from, to);
        }
        self
    }

    /// The frame with `text` as the whole first row of its box, which holds
    /// the queue's placeholder.
    fn typing(mut self, text: &str) -> Self {
        let row = self
            .rows
            .iter_mut()
            .rfind(|row| row.contains("Press up to edit queued messages"))
            .expect("the box holds the placeholder");
        text.clone_into(row);
        self
    }

    /// The frame scrolled up by `count` rows, so its top ones are gone.
    fn scrolled(mut self, count: usize) -> Self {
        self.rows.drain(..count);
        self.filled.drain(..count);
        self
    }

    fn read(&self) -> Option<QueueReading> {
        read_queue(
            &self.rows,
            &vec![String::new(); self.rows.len()],
            &self.filled,
        )
    }
}

/// The capture `$name` of the daemon's screen fixtures.
macro_rules! frame {
    ($name:literal) => {
        Frame::new(
            include_str!(concat!(
                "../../../../../daemon/src/screen/fixtures/",
                $name,
                ".txt"
            )),
            include_str!(concat!(
                "../../../../../daemon/src/screen/fixtures/",
                $name,
                ".filled"
            )),
        )
    };
}

/// The captures `$name`, each beside its name.
macro_rules! frames {
    ($($name:literal),+ $(,)?) => {
        vec![$(($name, frame!($name))),+]
    };
}

fn queue(commands: &[&str], bangs: &[&str]) -> QueueReading {
    let commands = commands
        .iter()
        .map(|&text| QueuedItem::Command(text.to_owned()));
    let bangs = bangs.iter().map(|&text| QueuedItem::Bang(text.to_owned()));
    QueueReading {
        items: commands.chain(bangs).collect(),
        shown: true,
        ..QueueReading::default()
    }
}

/// The texts of the slash commands `reading` lists, top to bottom.
fn commands(reading: &QueueReading) -> Vec<&str> {
    reading
        .items
        .iter()
        .filter_map(|item| match item {
            QueuedItem::Command(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The texts of the plain messages `reading` lists, top to bottom.
fn messages(reading: &QueueReading) -> Vec<&str> {
    reading
        .items
        .iter()
        .filter_map(|item| match item {
            QueuedItem::Message(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// Each of `frames` reads as `expected`, whatever messages it lists beside
/// the commands and the bangs.
fn assert_all(frames: &[(&str, Frame)], expected: &QueueReading) {
    for (name, frame) in frames {
        let reading = frame.read().map(|mut reading| {
            reading
                .items
                .retain(|item| !matches!(item, QueuedItem::Message(_)));
            reading
        });
        assert_eq!(reading.as_ref(), Some(expected), "{name}");
    }
}

/// Assert that `frame` reads as a queue of `commands` and `messages`, cut
/// off at the top when `partial`.
fn assert_lists(name: &str, frame: &Frame, slashes: &[&str], plain: &[&str], partial: bool) {
    let reading = frame.read().expect("the queue reads");
    assert!(reading.shown, "{name}");
    assert_eq!(reading.partial, partial, "{name}");
    assert_eq!(commands(&reading), slashes, "{name}");
    assert_eq!(messages(&reading), plain, "{name}");
    assert_eq!(
        reading.items.len(),
        slashes.len() + plain.len(),
        "{name}: nothing else is listed"
    );
}

#[test]
fn a_queued_slash_command_reads_in_both_looks() {
    let frames = frames![
        "claude--v2358-queued-slash-w60",
        "claude--v2358-queued-slash-w120",
        "c2358-queued-slash-w60",
        "c2358-queued-slash-w120",
    ];
    assert_all(&frames, &queue(&["/prepare-release"], &[]));
}

#[test]
fn a_queued_command_keeps_its_arguments() {
    let frames = frames![
        "claude--v2358-queued-slash-args-w60",
        "claude--v2358-queued-slash-args-w120",
        "c2358-queued-slash-args-w120",
    ];
    assert_all(&frames, &queue(&["/prepare-release v0.24 soon"], &[]));
}

#[test]
fn queued_plain_messages_show_a_queue_with_no_command() {
    let frames = frames![
        "claude--v2358-queued-plain-w60",
        "claude--v2358-queued-plain-w120",
        "c2358-queued-plain-w120",
        "claude--v2358-queued-just-sent-w60",
        "claude--v2358-queued-just-sent-w120",
    ];
    assert_all(&frames, &queue(&[], &[]));
}

#[test]
fn a_command_between_two_messages_reads() {
    let frames = frames![
        "claude--v2358-queued-three-w60",
        "claude--v2358-queued-three-w120",
        "c2358-queued-three-w60",
        "c2358-queued-three-w120",
    ];
    assert_all(&frames, &queue(&["/prepare-release now"], &[]));
}

#[test]
fn a_queued_shell_command_reads_as_a_bang() {
    let frames = frames![
        "claude--v2358-queued-bang-w60",
        "claude--v2358-queued-bang-w120",
        "c2358-queued-bang-w120",
    ];
    assert_all(&frames, &queue(&[], &["ls"]));
}

#[test]
fn commands_and_bangs_read_together() {
    let frames = frames![
        "claude--v2358-queued-up-w60-before",
        "c2358-queued-up-w120-before",
    ];
    assert_all(&frames, &queue(&["/prepare-release"], &["ls"]));
}

#[test]
fn a_bang_left_after_up_reads_over_the_draft() {
    let frames = frames![
        "claude--v2358-queued-up-w60",
        "claude--v2358-queued-up-w120",
        "c2358-queued-up-w120",
    ];
    assert_all(&frames, &queue(&[], &["ls"]));
}

#[test]
fn a_quoted_queue_is_not_one() {
    let frames = frames![
        "claude--v2358-queued-quote-w60",
        "claude--v2358-queued-quote-w120",
        "c2358-queued-quote-w60",
    ];
    assert_all(&frames, &queue(&[], &[]));
}

#[test]
fn an_empty_box_after_the_queue_drains_shows_none() {
    let frames = frames![
        "claude--v2358-queued-slash-w60-after",
        "claude--v2358-queued-slash-w120-after",
        "c2358-queued-slash-w60-after",
        "c2358-queued-slash-w120-after",
        "claude--v2358-queued-slash-args-w60-after",
        "claude--v2358-queued-slash-args-w120-after",
        "c2358-queued-slash-args-w120-after",
        "claude--v2358-queued-plain-w60-after",
        "claude--v2358-queued-plain-w120-after",
        "c2358-queued-plain-w120-after",
        "claude--v2358-queued-three-w60-after",
        "claude--v2358-queued-three-w120-after",
        "c2358-queued-three-w60-after",
        "c2358-queued-three-w120-after",
        "claude--v2358-queued-bang-w60-after",
        "claude--v2358-queued-bang-w120-after",
        "c2358-queued-bang-w120-after",
        "claude--v2358-queued-just-sent-w60-after",
        "claude--v2358-queued-just-sent-w120-after",
        "claude--v2358-queued-up-w60-after",
        "claude--v2358-queued-up-w120-after",
        "c2358-queued-up-w120-after",
        "claude--v2358-queued-quote-w60-after",
        "claude--v2358-queued-quote-w120-after",
        "c2358-queued-quote-w60-after",
    ];
    assert_all(&frames, &QueueReading::default());
}

#[test]
fn the_queue_reads_from_the_spinner_with_no_hint_row() {
    for (name, frame) in frames![
        "claude--v2358-queued-slash-w60",
        "c2358-queued-slash-w120",
        "claude--v2358-queued-three-w120",
    ] {
        let expected = frame.read();
        assert!(
            expected.as_ref().is_some_and(|queue| queue.shown),
            "{name} reads with its hint"
        );
        assert_eq!(frame.without_hint().read(), expected, "{name}");
    }
}

#[test]
fn a_cut_command_ends_in_an_ellipsis() {
    for (name, frame) in frames!["claude--v2358-queued-cut-w60", "c2358-queued-cut-w60"] {
        let reading = frame
            .edited("word001", "/ord001")
            .read()
            .expect("the queue reads");
        let listed = commands(&reading);
        assert_eq!(listed.len(), 1, "{name}: {reading:?}");
        let command = listed[0];
        assert!(command.starts_with("/ord001 word002 "), "{name}: {command}");
        assert!(
            command.contains(" word007 word008 "),
            "{name}: rows join with one space: {command}"
        );
        assert!(command.ends_with(" …"), "{name}: {command}");
        assert!(!command.contains("lines"), "{name}: {command}");
    }
}

#[test]
fn a_draft_with_no_hint_row_cannot_say() {
    for (name, frame) in frames!["claude--v2358-queued-up-w60", "c2358-queued-up-w120"] {
        assert_eq!(frame.without_hint().read(), None, "{name}");
    }
}

#[test]
fn a_suggestion_shows_no_queue() {
    let frame = Frame::plain(boxed(&["● Done.", ""], &["❯ write todo.py"]));
    let dim: Vec<String> = frame
        .rows
        .iter()
        .map(|row| {
            if row.starts_with('❯') {
                "   rite todo.py".to_owned()
            } else {
                String::new()
            }
        })
        .collect();
    assert_eq!(
        read_queue(&frame.rows, &dim, &frame.filled),
        Some(QueueReading::default())
    );
    assert_eq!(frame.read(), None, "the same text typed is a draft");
}

#[test]
fn a_dialog_an_overlay_and_a_shell_cannot_say() {
    let footer = "Esc to cancel · Tab to amend";
    let dialog = permission(&["❯ 1. Yes", "  2. No"], Some(footer));
    assert_eq!(Frame::plain(dialog).read(), None, "a dialog");
    let overlay = include_str!("../../../../../daemon/src/screen/fixtures/claude--v2346-btw.txt");
    let overlay = overlay.lines().map(str::to_owned).collect();
    assert_eq!(Frame::plain(overlay).read(), None, "an overlay");
    let shell = vec!["PS C:\\work>".to_owned()];
    assert_eq!(Frame::plain(shell).read(), None, "no box");
}

#[test]
fn an_agents_view_cannot_say() {
    let view = include_str!(
        "../../../../../daemon/src/screen/fixtures/v195-agent-view-chat-about-this-text-queued-to-agent.txt"
    );
    let view = view.lines().map(str::to_owned).collect();
    assert_eq!(Frame::plain(view).read(), None);
}

#[test]
fn a_side_panel_is_cut_off_first() {
    let mut frame = frame!("claude--v2358-queued-slash-w60");
    for row in &mut frame.rows {
        let pad = 70 - row.chars().count();
        row.push_str(&" ".repeat(pad));
        row.push_str("│ notes.md");
    }
    assert_all(
        &[("a side panel", frame)],
        &queue(&["/prepare-release"], &[]),
    );
}

#[test]
fn the_other_messages_listed_read_too() {
    let delivered_first = ["please start the work", "also run clippy"];
    for (name, frame) in frames![
        "claude--v2358-queued-plain-w60",
        "claude--v2358-queued-plain-w120",
        "c2358-queued-plain-w120",
    ] {
        assert_lists(name, &frame, &[], &delivered_first, false);
    }
    for (name, frame) in frames![
        "claude--v2358-queued-quote-w60",
        "claude--v2358-queued-quote-w120",
        "c2358-queued-quote-w60",
    ] {
        assert_lists(name, &frame, &[], &["also run clippy"], false);
    }
    let three = ["also run clippy", "then tell me the time"];
    let command = ["/prepare-release now"];
    assert_lists(
        "a card above the queue",
        &frame!("c2358-queued-three-w60"),
        &command,
        &three,
        false,
    );
    let after_delivered = [&delivered_first[..1], &three].concat();
    for (name, frame) in frames![
        "claude--v2358-queued-three-w60",
        "claude--v2358-queued-three-w120",
        "c2358-queued-three-w120",
    ] {
        assert_lists(name, &frame, &command, &after_delivered, false);
    }
}

#[test]
fn a_command_and_messages_read_in_the_screens_order() {
    let message = |text: &str| QueuedItem::Message(text.to_owned());
    let three = [
        message("also run clippy"),
        QueuedItem::Command("/prepare-release now".to_owned()),
        message("then tell me the time"),
    ];
    let mut after_delivered = vec![message("please start the work")];
    after_delivered.extend_from_slice(&three);
    for (name, frame) in frames![
        "claude--v2358-queued-three-w60",
        "claude--v2358-queued-three-w120",
        "c2358-queued-three-w120",
    ] {
        let reading = frame.read().expect("the queue reads");
        assert_eq!(reading.items, after_delivered, "{name}");
    }
    let reading = frame!("c2358-queued-three-w60")
        .read()
        .expect("the queue reads");
    assert_eq!(reading.items, three, "a card above the queue");
}

#[test]
fn a_cut_message_ends_in_an_ellipsis() {
    for (name, frame) in frames!["claude--v2358-queued-cut-w60", "c2358-queued-cut-w60"] {
        let reading = frame.read().expect("the queue reads");
        let listed = messages(&reading);
        let message = listed.last().expect("the message is listed");
        assert!(message.starts_with("word001 word002 "), "{name}: {message}");
        assert!(message.ends_with(" …"), "{name}: {message}");
    }
}

#[test]
fn an_item_on_the_top_row_is_left_out() {
    let then = ["then tell me the time"];
    let command = ["/prepare-release now"];
    for (name, frame, also, slash) in [
        (
            "claude w60",
            frame!("claude--v2358-queued-three-w60"),
            8,
            10,
        ),
        (
            "claude w120",
            frame!("claude--v2358-queued-three-w120"),
            8,
            10,
        ),
        // The rows with a background around the text count as the item's.
        ("themed w60, pad", frame!("c2358-queued-three-w60"), 19, 23),
        ("themed w60, text", frame!("c2358-queued-three-w60"), 20, 24),
        (
            "themed w120, pad",
            frame!("c2358-queued-three-w120"),
            10,
            14,
        ),
        (
            "themed w120, foot",
            frame!("c2358-queued-three-w120"),
            12,
            16,
        ),
    ] {
        assert_lists(name, &frame.clone().scrolled(also), &command, &then, true);
        assert_lists(name, &frame.scrolled(slash), &[], &then, true);
    }
}

#[test]
fn a_blank_top_row_over_a_whole_item_keeps_it() {
    for (name, frame, blank) in [
        ("claude w60", frame!("claude--v2358-queued-three-w60"), 9),
        ("claude w120", frame!("claude--v2358-queued-three-w120"), 9),
        ("themed w60", frame!("c2358-queued-three-w60"), 22),
        ("themed w120", frame!("c2358-queued-three-w120"), 13),
    ] {
        let scrolled = frame.scrolled(blank);
        assert!(scrolled.rows[0].is_empty() && !scrolled.filled[0], "{name}");
        let command = ["/prepare-release now"];
        assert_lists(name, &scrolled, &command, &["then tell me the time"], true);
    }
}

#[test]
fn a_top_row_that_ends_a_cut_message_leaves_it_out() {
    for (name, frame, cut) in [
        ("claude", frame!("claude--v2358-queued-cut-w60"), 21),
        ("themed", frame!("c2358-queued-cut-w60"), 23),
    ] {
        let scrolled = frame.scrolled(cut);
        assert!(scrolled.rows[0].trim().starts_with("… +"), "{name}");
        assert_lists(name, &scrolled, &[], &[], true);
        assert_lists(name, &scrolled.scrolled(1), &[], &[], true);
    }
}

#[test]
fn a_reply_row_on_top_is_no_cut_queue() {
    for (name, frame, reply) in [
        ("claude w60", frame!("claude--v2358-queued-quote-w60"), 18),
        ("claude w120", frame!("claude--v2358-queued-quote-w120"), 18),
        ("themed w60", frame!("c2358-queued-quote-w60"), 23),
    ] {
        let scrolled = frame.scrolled(reply);
        assert!(!scrolled.rows[0].is_empty(), "{name}");
        assert_lists(name, &scrolled, &[], &["also run clippy"], false);
    }
}

#[test]
fn a_box_in_bash_mode_reads_only_by_the_hint_row() {
    for (name, frame) in frames!["claude--v2358-queued-three-w60", "c2358-queued-three-w60"] {
        let expected = frame.read();
        for typed in ["!", "! ls"] {
            let bash = frame.clone().typing(typed);
            assert_eq!(bash.read(), expected, "{name}: {typed}");
            assert_eq!(bash.without_hint().read(), None, "{name}: {typed}");
        }
    }
}
