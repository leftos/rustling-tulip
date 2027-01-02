//! The answer recipes a plugin hands the daemon: the keys that answer a
//! prompt its screen reader found, in groups, each with the reading the
//! daemon waits for before it types the next group.
//!
//! Keys are a closed set: there is no general ctrl key (only the prompt
//! stash, ctrl+s, and the line clear, ctrl+u), so no recipe can open Rewind
//! or interrupt a turn. Esc is there to close an overlay the agent drew.
//! These types never cross the wire.

use protocol::ChatPromptKind;

/// One key a recipe types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// A digit key, 0 to 9.
    Digit(u8),
    /// Tab.
    Tab,
    /// Enter.
    Enter,
    /// Backspace.
    Backspace,
    /// The up arrow.
    Up,
    /// The down arrow.
    Down,
    /// The left arrow.
    Left,
    /// The right arrow.
    Right,
    /// Text typed as it is, without Enter.
    Text(String),
    /// ctrl+s: the prompt stash.
    Stash,
    /// ctrl+u: the line clear.
    ClearLine,
    /// Esc, which closes an overlay.
    Esc,
    /// ctrl+x: the chord prefix that, with Tab after it in the same write,
    /// focuses a Heads up notice and scrolls it to its key row.
    CtrlX,
}

impl Key {
    /// The digit key for `n`, or `None` when `n` takes more than one key.
    #[must_use]
    pub fn digit(n: u32) -> Option<Self> {
        u8::try_from(n).ok().filter(|&d| d <= 9).map(Self::Digit)
    }

    /// The bytes the key writes to the PTY.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Digit(d) => vec![b'0' + d],
            Self::Tab => b"\t".to_vec(),
            Self::Enter => b"\r".to_vec(),
            Self::Backspace => vec![0x7f],
            Self::Up => b"\x1b[A".to_vec(),
            Self::Down => b"\x1b[B".to_vec(),
            Self::Right => b"\x1b[C".to_vec(),
            Self::Left => b"\x1b[D".to_vec(),
            Self::Text(text) => text.as_bytes().to_vec(),
            Self::Stash => vec![0x13],
            Self::ClearLine => vec![0x15],
            Self::Esc => vec![0x1b],
            Self::CtrlX => vec![0x18],
        }
    }
}

/// The reading a step waits for before the recipe goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenExpect {
    /// No prompt is up any more.
    DialogGone,
    /// The same prompt is still up.
    SameDialog,
    /// The same dialog is still up, changed or not: for a key that may do
    /// nothing, such as a step past the end of a range.
    SameDialogMayStay,
    /// A new prompt of this kind is up.
    NextPrompt(ChatPromptKind),
    /// The composer reads ready or working.
    ComposerReady,
    /// The cursor is on this option.
    OptionSelected(u32),
    /// This option is ticked (`true`) or not.
    OptionTicked(u32, bool),
    /// The option at this number reads exactly this text: its label, a
    /// revisited answer's trailing `✔` dropped, and the rows it wraps onto,
    /// with all whitespace removed; on a pick-several question it must be
    /// ticked too.
    FieldReads(u32, String),
    /// A Heads up notice now lists its choices.
    OptionsShown,
    /// A Heads up notice took its digit: the notice is gone or has moved on,
    /// or a box that held no text before is not left holding text under a
    /// notice.
    NoticeAnswered,
    /// No check.
    Any,
}

/// One group of keys typed together, and the reading to wait for after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeStep {
    /// The keys, in order.
    pub keys: Vec<Key>,
    /// What the screen must read once they are typed.
    pub expect: ScreenExpect,
}

/// The keys that answer one prompt, in steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerRecipe {
    /// The steps, in order.
    pub steps: Vec<RecipeStep>,
}

/// Why a plugin has no recipe for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerRefusal {
    /// The plugin answers no prompt of this kind.
    Unsupported,
    /// The prompt has no option with this number.
    UnknownOption(u32),
    /// This answer does not fit this prompt.
    NotThisDialog,
    /// The answer's text is empty.
    TextEmpty,
    /// The answer's text holds a control character, a newline or a tab
    /// included: a recipe types its text as keys, so one would act as a key.
    ControlCharacter,
    /// The option's number takes more than one key.
    TooManyOptions,
}

/// Which part of the screen the arrow keys and Enter go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyHolder {
    /// The input box.
    Box,
    /// The agents panel under the box.
    Panel,
    /// The tasks pill on the mode line.
    TasksPill,
}

/// Which conversation a session's screen shows and where its keys go, as
/// the agent's plugin reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewReading {
    /// The description at the right end of the rule over the box (`─ Sleeper A ─`); `None` in the main conversation's view.
    pub agent_in_view: Option<String>,
    /// Which part of the screen holds the keys.
    pub key_holder: KeyHolder,
    /// `› stashed` shows at the right end of the mode line.
    pub stashed: bool,
    /// The box's first line of text; `None` when the box is empty or shows only its placeholder (`Message @…`).
    pub box_first_line: Option<String>,
    /// A dialog other than the Heads up notice is up (the box is replaced).
    pub dialog: bool,
    /// The agents panel's rows in order; row 0 is `main`. Empty when no panel shows.
    pub panel: Vec<String>,
    /// The panel row the cursor (`❯`) is on.
    pub panel_cursor: Option<usize>,
    /// The panel row in view (the filled dot `●`).
    pub panel_in_view: Option<usize>,
}

/// The draft an agent's prompt box holds, as the agent's plugin reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftReading {
    /// The draft's text, its rows joined the way the agent's box wraps them.
    pub text: String,
    /// The box shows a paste or an image as a placeholder, so `text` is not
    /// the whole draft.
    pub pasted: bool,
    /// The box shows the whole draft; `false` when it scrolls and may show
    /// only its end.
    pub whole: bool,
    /// The box rows the draft takes.
    pub rows: usize,
}

/// The running work a session's screen counts, as the agent's plugin reads
/// it: counts only, with no names or ages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScreenWork {
    /// The subagents the screen shows running.
    pub subagents: u32,
    /// The background shells the screen counts.
    pub shells: u32,
}

/// What the row an agent draws while it works says of a compaction, as the
/// agent's plugin reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionRow {
    /// The row says the conversation is being compacted.
    Running {
        /// How long it has run, by the row's own count; none when the row
        /// shows no count that reads.
        seconds: Option<u64>,
    },
    /// The agent works, and its row says something else.
    OtherSpinner,
    /// No such row shows: the agent does not work.
    NoSpinner,
}

/// What the row an agent draws while it works says it is doing, as the
/// agent's plugin reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityRow {
    /// The row says what is being done, in the agent's own words.
    Doing(String),
    /// The agent works, and its row says no such thing.
    Unsaid,
    /// No such row shows: the agent does not work.
    NoSpinner,
}

/// The queue of messages a session's screen shows waiting for the agent, as
/// the agent's plugin reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueReading {
    /// What the screen lists as waiting, top to bottom. Delivered ones drawn
    /// right above the queue are among them, since the screen draws both
    /// alike.
    pub items: Vec<QueuedItem>,
    /// Whether the screen shows that anything waits; `false` leaves the list
    /// empty.
    pub shown: bool,
    /// Whether the queue may go on above the screen's top row, so the list
    /// may lack its first messages.
    pub partial: bool,
}

/// One item of a [`QueueReading`]. A text the screen cuts ends in `…`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueuedItem {
    /// A slash command, as typed (`/x args`).
    Command(String),
    /// A shell command, without its `! `.
    Bang(String),
    /// Any other message, without the prompt mark.
    Message(String),
}

/// The view a run of keys is to bring up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewGoal {
    /// The main conversation, with the box holding the keys.
    Main,
    /// The agent on this panel row, with the box holding the keys.
    Agent {
        /// The panel row; row 0 is `main`.
        row: usize,
    },
}

/// What to do next on the way to a [`ViewGoal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewStep {
    /// Press this key, then read the screen again.
    Press(Key),
    /// The goal's view is up and the box holds the keys.
    Done,
    /// No key leads there from this reading.
    Refuse(ViewRefusal),
}

/// Why no key leads to a [`ViewGoal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewRefusal {
    /// The plugin reads no views.
    Unsupported,
    /// A dialog holds the keys.
    DialogUp,
    /// The panel holds the keys but no row shows the cursor.
    NoPanel,
    /// The panel has no row this goal names.
    RowMissing,
}

#[cfg(test)]
mod tests {
    use super::Key;

    #[test]
    fn key_bytes() {
        let cases: [(Key, &[u8]); 9] = [
            (Key::Digit(0), b"0"),
            (Key::Digit(7), b"7"),
            (Key::Tab, b"\t"),
            (Key::Enter, b"\r"),
            (Key::Up, b"\x1b[A"),
            (Key::Down, b"\x1b[B"),
            (Key::Right, b"\x1b[C"),
            (Key::Left, b"\x1b[D"),
            (Key::Text("ok ✓".to_string()), "ok ✓".as_bytes()),
        ];
        for (key, bytes) in cases {
            assert_eq!(key.to_bytes(), bytes, "{key:?}");
        }
    }

    #[test]
    fn ctrl_x_is_byte_0x18() {
        assert_eq!(Key::CtrlX.to_bytes(), vec![0x18]);
    }

    #[test]
    fn esc_writes_the_escape_byte() {
        assert_eq!(Key::Esc.to_bytes(), vec![0x1b]);
    }

    #[test]
    fn stash_key_writes_ctrl_s() {
        assert_eq!(Key::Stash.to_bytes(), vec![0x13]);
    }

    #[test]
    fn clear_line_writes_ctrl_u() {
        assert_eq!(Key::ClearLine.to_bytes(), vec![0x15]);
    }

    #[test]
    fn backspace_writes_del() {
        assert_eq!(Key::Backspace.to_bytes(), vec![0x7f]);
    }

    #[test]
    fn digit_refuses_ten() {
        assert_eq!(Key::digit(0), Some(Key::Digit(0)));
        assert_eq!(Key::digit(9), Some(Key::Digit(9)));
        assert_eq!(Key::digit(10), None);
        assert_eq!(Key::digit(u32::MAX), None);
    }
}
