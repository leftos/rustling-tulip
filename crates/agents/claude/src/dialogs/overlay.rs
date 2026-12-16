//! The full-screen overlays the chat can close (Rewind and `/btw` among
//! them): how each is recognised, read and closed.

use agent_api::{AnswerRecipe, AnswerRefusal, Key, RecipeStep, ScreenExpect};
use protocol::{ChatAnswerKind, ChatOption, ChatPrompt, ChatPromptKind};

use super::recipes::{cursor_move, one_step};
use super::rows::{
    box_rules, cap_body, collect_options, footer_text, hint_contains, hint_is, numbered,
    numbered_row_is, row_block,
};
use super::{BASH_MODE, CLOSE_LABEL, CURSOR, PANEL_EDGE};

/// How many non-empty rows at the bottom are searched for an overlay's keys.
const OVERLAY_ROWS: usize = 4;

/// How an overlay's key line is found among the bottom rows.
enum OverlayMatch {
    /// A row holds this text.
    Contains(&'static str),
    /// A row holds this key hint, ASCII case aside.
    Hint(&'static str),
    /// A row is this key hint and nothing else, spaces and ASCII case aside.
    HintRow(&'static str),
    /// The footer from a row on, joined across the rows a narrow pane wraps
    /// it onto ([`footer_text`]), holds this key hint, ASCII case aside.
    Footer(&'static str),
    /// A row is a numbered option with this label, the cursor's or not
    /// (`❯ 3. Summarize up to here`), a hint allowed after a word break.
    NumberedRow(&'static str),
}

impl OverlayMatch {
    /// Whether `row` is the overlay's key line.
    /// Whether `rows[index]` is this overlay's key line.
    fn matches(&self, rows: &[String], index: usize) -> bool {
        let row = rows[index].as_str();
        match self {
            Self::Contains(text) => row.contains(text),
            Self::Hint(hint) => hint_contains(row, hint),
            Self::HintRow(hint) => hint_is(row.trim(), hint),
            Self::Footer(hint) => hint_contains(&footer_text(rows, index), hint),
            Self::NumberedRow(label) => numbered_row_is(row, label),
        }
    }
}

/// The key that closes an overlay.
enum CloseKey {
    /// `q`.
    Q,
    /// Esc.
    Esc,
}

/// Where an overlay's prompt body comes from.
enum OverlayBody {
    /// The same text on every screen.
    Fixed(&'static str),
    /// Read from the screen's rows.
    Read(fn(&[String]) -> String),
}

/// How the chat closes an overlay: its prompt's subject, the key and the
/// reading to wait for after it.
pub(super) struct OverlayClose {
    label: &'static str,
    /// The prompt's body, when `rows` names no reader.
    body: OverlayBody,
    /// The reader for the rows an overlay offers as options beside its
    /// Close, with the prompt's body; none for an overlay offering only
    /// Close.
    rows: Option<fn(&[String]) -> RewindRows>,
    key: CloseKey,
    expect: ScreenExpect,
}

/// The options an overlay's rows reader offers, the option the cursor is on
/// and the prompt's body, which is the reader's to give.
#[derive(Default)]
struct RewindRows {
    options: Vec<ChatOption>,
    cursor: Option<u32>,
    body: String,
}

/// One overlay: how its key line is found, the name the chat gives it, and
/// its Close, when the chat offers one.
pub(super) struct OverlayRow {
    matched: OverlayMatch,
    pub(super) name: &'static str,
    pub(super) close: Option<OverlayClose>,
}

/// The overlays, the first whose key line is among the bottom rows winning.
/// The transcript search's Esc goes
/// back to the transcript, whose own prompt then offers its Close; what Esc
/// leads to on Rewind's choice screen is not known.
static OVERLAYS: [OverlayRow; 8] = [
    OverlayRow {
        matched: OverlayMatch::Contains("Showing detailed transcript"),
        name: "transcript",
        close: Some(OverlayClose {
            label: "Transcript",
            body: OverlayBody::Fixed(""),
            rows: None,
            key: CloseKey::Q,
            expect: ScreenExpect::DialogGone,
        }),
    },
    OverlayRow {
        matched: OverlayMatch::Hint("q/ctrl+o to exit"),
        name: "transcript_shortcuts",
        close: Some(OverlayClose {
            label: "Transcript shortcuts",
            body: OverlayBody::Fixed(""),
            rows: None,
            key: CloseKey::Q,
            expect: ScreenExpect::DialogGone,
        }),
    },
    OverlayRow {
        matched: OverlayMatch::Contains("⌕ Search transcript"),
        name: "transcript_search",
        close: Some(OverlayClose {
            label: "Transcript search",
            body: OverlayBody::Fixed(""),
            rows: None,
            key: CloseKey::Esc,
            expect: ScreenExpect::NextPrompt(ChatPromptKind::Overlay),
        }),
    },
    OverlayRow {
        matched: OverlayMatch::Hint("f to fork · Esc to close"),
        name: "btw",
        close: Some(OverlayClose {
            label: "Side question",
            body: OverlayBody::Read(btw_answered),
            rows: None,
            key: CloseKey::Esc,
            expect: ScreenExpect::DialogGone,
        }),
    },
    OverlayRow {
        matched: OverlayMatch::HintRow("Esc to close"),
        name: "btw_pending",
        close: Some(OverlayClose {
            label: "Side question",
            body: OverlayBody::Read(btw_pending),
            rows: None,
            key: CloseKey::Esc,
            expect: ScreenExpect::DialogGone,
        }),
    },
    OverlayRow {
        matched: OverlayMatch::Footer(REWIND_FOOTER),
        name: "rewind",
        close: Some(OverlayClose {
            label: "Rewind",
            body: OverlayBody::Fixed(""),
            rows: Some(rewind_picker),
            key: CloseKey::Esc,
            expect: ScreenExpect::Any,
        }),
    },
    OverlayRow {
        matched: OverlayMatch::NumberedRow("Summarize up to here"),
        name: "rewind_restore",
        close: Some(OverlayClose {
            label: "Rewind",
            body: OverlayBody::Fixed(""),
            rows: Some(rewind_choice),
            key: CloseKey::Esc,
            expect: ScreenExpect::Any,
        }),
    },
    // The "Background this session?" dialog older versions draw on Left Left.
    OverlayRow {
        matched: OverlayMatch::Contains("1. Background anyway"),
        name: "background",
        close: None,
    },
];

/// The overlay whose key line is among the bottom rows; none while those
/// rows hold the input box, whose draft may read like a key line. An
/// overlay draws over the whole screen, the box included.
pub(super) fn overlay(rows: &[String]) -> Option<&'static OverlayRow> {
    let bottom: Vec<usize> = (0..rows.len())
        .rev()
        .filter(|&index| !rows[index].trim().is_empty())
        .take(OVERLAY_ROWS)
        .collect();
    if shows_input_box(rows, &bottom) {
        return None;
    }
    OVERLAYS.iter().find(|overlay| {
        bottom
            .iter()
            .any(|&index| overlay.matched.matches(rows, index))
    })
}

/// Whether the input box is among the rows at `bottom`: its rules (the
/// last two) with the lower one there, and a first row starting with the
/// box's prompt, `❯` or bash mode's `!`.
fn shows_input_box(rows: &[String], bottom: &[usize]) -> bool {
    let Some((top, under)) = box_rules(rows) else {
        return false;
    };
    let first = rows[top + 1..under]
        .iter()
        .map(|row| row.trim())
        .find(|row| !row.is_empty());
    bottom.contains(&under)
        && first.is_some_and(|row| row.starts_with(CURSOR) || row.starts_with(BASH_MODE))
}

/// The prompt an overlay the chat can close shows on the screen whose rows
/// are `rows`: its label, its body and its Close, numbered after the rows its
/// reader offers as options.
pub(super) fn close_prompt(close: &OverlayClose, rows: &[String]) -> ChatPrompt {
    let body = match close.rows {
        Some(reader) => reader(rows).body,
        None => match close.body {
            OverlayBody::Fixed(text) => text.to_owned(),
            OverlayBody::Read(reader) => reader(rows),
        },
    };
    let read = close.rows.map(|reader| reader(rows)).unwrap_or_default();
    let (mut options, cursor) = (read.options, read.cursor);
    options.push(ChatOption {
        number: options.last().map_or(1, |option| option.number + 1),
        label: CLOSE_LABEL.to_owned(),
        description: None,
        selected: false,
    });
    ChatPrompt {
        id: String::new(),
        kind: ChatPromptKind::Overlay,
        subject: close.label.to_owned(),
        body,
        options,
        questions: Vec::new(),
        can_amend: false,
        always_allow_tip: None,
        multi: false,
        cursor,
        adjust: None,
        preview: None,
    }
}

/// The title row both Rewind screens draw.
const REWIND_TITLE: &str = "Rewind";

/// The Rewind picker's footer row.
const REWIND_FOOTER: &str = "Enter to continue · Esc to cancel";

/// The head of the Rewind picker's heading row, the one under its title.
const REWIND_HEADING: &str = "Restore the code and/or conversation";

/// The Rewind picker's last row: the conversation as it stands.
const REWIND_CURRENT: &str = "(current)";

/// The Rewind picker's messages as options, the row the cursor is on and its
/// body, from the rows between its title and footer: a block of an indented
/// text row and its one sub-line is a message, its text the label and its
/// sub-line the description; a block reading `(current)` is the
/// conversation's end, with no sub-line. Messages are numbered from the top
/// of the whole list, counting the messages the `↑ N more` mark hides, so a
/// row keeps its number as the window scrolls. An `↑ N more` or `↓ N more`
/// row is a scroll mark, not a message: its count goes into a second body
/// paragraph, so the first one does not move with scrolling or the cursor.
fn rewind_picker(rows: &[String]) -> RewindRows {
    // The title is the row directly above the heading: a message reading
    // `Rewind` sits below it and is no title.
    let Some(heading) = rows
        .iter()
        .position(|row| row.trim_start().starts_with(REWIND_HEADING))
    else {
        return RewindRows::default();
    };
    let Some(title) = rows[..heading]
        .iter()
        .rposition(|row| row.trim() == REWIND_TITLE)
    else {
        return RewindRows::default();
    };
    // A narrow pane wraps the footer, so its rows are read joined.
    let footer = (title + 1..rows.len())
        .find(|&index| hint_contains(&footer_text(rows, index), REWIND_FOOTER))
        .unwrap_or(rows.len());
    let mut blocks = rows[title + 1..footer]
        .split(|row| row.trim().is_empty())
        .filter(|block| !block.is_empty());
    let _ = blocks.next();
    let mut body = rows[heading].trim().to_owned();
    let mut earlier = None;
    let mut later = None;
    let mut number = 0;
    let mut options: Vec<ChatOption> = Vec::new();
    for block in blocks {
        let block = strip_marks(block, &mut earlier, &mut later);
        let Some(row) = block.first() else {
            continue;
        };
        let (selected, text) = cursor_row(row);
        // The up mark heads the first message's block, so its count is known
        // before that message is numbered.
        if options.is_empty() {
            number = earlier
                .and_then(|count| u32::try_from(count).ok())
                .unwrap_or(0);
        }
        number += 1;
        let description = block
            .get(1)
            .map(|row| row.trim())
            .filter(|line| !line.is_empty())
            .map(str::to_owned);
        options.push(ChatOption {
            number,
            label: text.to_owned(),
            description: if text == REWIND_CURRENT {
                None
            } else {
                description
            },
            selected,
        });
    }
    append_hidden(&mut body, earlier, later);
    RewindRows {
        cursor: options
            .iter()
            .find(|option| option.selected)
            .map(|option| option.number),
        options,
        body: cap_body(body),
    }
}

/// `block` after the scroll marks heading it, each one's count recorded in
/// `earlier` (`↑ N more`) or `later` (`↓ N more`). A scroll mark heads the
/// block of the message it sits above.
fn strip_marks<'a>(
    mut block: &'a [String],
    earlier: &mut Option<usize>,
    later: &mut Option<usize>,
) -> &'a [String] {
    while let Some((up, count)) = block.first().and_then(|row| scroll_mark(cursor_row(row).1)) {
        if up {
            *earlier = Some(count);
        } else {
            *later = Some(count);
        }
        block = &block[1..];
    }
    block
}

/// `body` with the second paragraph naming the messages a Rewind picker's
/// scroll marks hide: `earlier` above the window, `later` below it.
fn append_hidden(body: &mut String, earlier: Option<usize>, later: Option<usize>) {
    let hidden: Vec<String> = [("earlier", earlier), ("later", later)]
        .into_iter()
        .filter_map(|(when, count)| count.map(|count| in_terminal(count, when)))
        .collect();
    if !hidden.is_empty() {
        body.push_str("\n\n");
        body.push_str(&hidden.join("\n"));
    }
}

/// "N earlier messages are in the terminal.", or its singular.
fn in_terminal(count: usize, when: &str) -> String {
    if count == 1 {
        format!("1 {when} message is in the terminal.")
    } else {
        format!("{count} {when} messages are in the terminal.")
    }
}

/// `row` after its cursor mark with its trailing spaces trimmed, and whether
/// it carries the cursor.
fn cursor_row(row: &str) -> (bool, &str) {
    let text = row.trim_start();
    match text.strip_prefix(CURSOR) {
        Some(rest) => (true, rest.trim_start().trim_end()),
        None => (false, text.trim_end()),
    }
}

/// The count a Rewind picker's scroll mark names, and whether it is the
/// `↑ N more` mark of the messages above the window rather than `↓ N more`.
fn scroll_mark(text: &str) -> Option<(bool, usize)> {
    let (up, rest) = match text.strip_prefix('↑') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('↓')?),
    };
    let count = rest.trim().strip_suffix("more")?.trim();
    Some((up, count.parse().ok()?))
}

/// The Rewind choice screen's numbered rows as options, the row the cursor
/// is on and its body, from the rows under its title: the heading and the
/// message quoted behind `│` (its rows joined with a space) as the first
/// paragraph, then the age row, the description lines and the warning as the
/// second, so the prompt keeps its identity as the cursor and the clock move.
fn rewind_choice(rows: &[String]) -> RewindRows {
    let Some(title) = rows.iter().rposition(|row| row.trim() == REWIND_TITLE) else {
        return RewindRows::default();
    };
    let end = rows[title + 1..]
        .iter()
        .rposition(|row| !row.trim().is_empty())
        .map_or(title + 1, |last| title + 1 + last + 1);
    let region = &rows[title + 1..end];
    let options = collect_options(region, |_| false);
    RewindRows {
        cursor: options
            .iter()
            .find(|option| option.selected)
            .map(|option| option.number),
        options,
        body: rewind_choice_body(region),
    }
}

/// One row of a Rewind choice screen's body.
enum ChoiceRow<'a> {
    /// The heading, `Restore to the point before you sent this message:`.
    Heading(&'a str),
    /// A row of the message quoted behind `│`.
    Quoted(&'a str),
    /// Any other line, from the age row to the warning.
    Line(&'a str),
}

/// `row` as a line of a Rewind choice screen's body; `None` for a blank row
/// or one of its numbered options. The first non-blank row is the heading.
fn choice_row(row: &str, first: bool) -> Option<ChoiceRow<'_>> {
    let text = row.trim();
    if text.is_empty() || numbered(text).is_some() {
        return None;
    }
    if first {
        return Some(ChoiceRow::Heading(text));
    }
    let Some(line) = text.strip_prefix(PANEL_EDGE) else {
        return Some(ChoiceRow::Line(text));
    };
    let line = line.trim();
    Some(if is_age_row(line) {
        ChoiceRow::Line(line)
    } else {
        ChoiceRow::Quoted(line)
    })
}

/// Whether `text` is a Rewind choice screen's age row, `(52s ago)`.
fn is_age_row(text: &str) -> bool {
    text.starts_with('(') && text.ends_with(" ago)")
}

/// A Rewind choice screen's body from its rows: the heading and the quoted
/// message as the first paragraph, then the age row, the other lines and the
/// warning as the second.
fn rewind_choice_body(region: &[String]) -> String {
    let mut heading = String::new();
    let mut quoted: Vec<&str> = Vec::new();
    let mut rest: Vec<&str> = Vec::new();
    let mut first = true;
    for row in region {
        match choice_row(row, first) {
            Some(ChoiceRow::Heading(text)) => {
                first = false;
                text.clone_into(&mut heading);
            }
            Some(ChoiceRow::Quoted(line)) => quoted.push(line),
            Some(ChoiceRow::Line(line)) => rest.push(line),
            None => {}
        }
    }
    let mut body = heading;
    if !quoted.is_empty() {
        body.push('\n');
        body.push_str(&quoted.join(" "));
    }
    if !rest.is_empty() {
        body.push_str("\n\n");
        body.push_str(&rest.join("\n"));
    }
    cap_body(body)
}

/// The mark a `/btw` side question's question row starts with.
const BTW_MARK: &str = "/btw ";

/// The character of the rule a `/btw` side question is drawn under.
const BTW_RULE: char = '▔';

/// A `/btw` side question on the screen whose rows are `rows`: the question
/// as typed, the index of the first row after it and the index of its
/// footer, the last row with text. The question runs from the first row
/// starting with `/btw ` under the last `▔` rule to the first blank row
/// before the footer, its rows trimmed and joined with spaces; with no
/// blank row there it is the `/btw ` row alone. None without a question row.
fn btw_rows(rows: &[String]) -> Option<(String, usize, usize)> {
    let start = rows
        .iter()
        .rposition(|row| row.trim_start().starts_with(BTW_RULE))
        .map_or(0, |index| index + 1);
    let footer = rows.iter().rposition(|row| !row.trim().is_empty())?;
    let first = (start..footer).find(|&index| rows[index].trim_start().starts_with(BTW_MARK))?;
    let head = rows[first].trim().strip_prefix(BTW_MARK)?.trim();
    let end = (first + 1..footer)
        .find(|&index| rows[index].trim().is_empty())
        .unwrap_or(first + 1);
    let question = std::iter::once(head)
        .chain(rows[first + 1..end].iter().map(|row| row.trim()))
        .collect::<Vec<_>>()
        .join(" ");
    Some((question, end, footer))
}

/// The body of a `/btw` side question still being answered: its question
/// alone, the spinner row under it left out; empty without a question row.
fn btw_pending(rows: &[String]) -> String {
    btw_rows(rows).map_or_else(String::new, |(question, _, _)| cap_body(question))
}

/// The body of an answered `/btw` side question: its question, a blank
/// line and the answer's rows between the question and the footer, their
/// shared indent taken off; empty without a question row.
fn btw_answered(rows: &[String]) -> String {
    let Some((text, after, footer)) = btw_rows(rows) else {
        return String::new();
    };
    let answer: Vec<&str> = rows[after..footer].iter().map(String::as_str).collect();
    let answer = row_block(&answer);
    if answer.is_empty() {
        return cap_body(text);
    }
    cap_body(format!("{text}\n\n{answer}"))
}

/// The answer to the overlay whose prompt is `prompt`: an option labelled
/// [`CLOSE_LABEL`], at whatever number it sits, types the key of the first
/// overlay labelled as the prompt's subject; any other option of a Rewind
/// prompt picks its row ([`rewind_answer`]). The two Rewind screens share a
/// label and a Close.
pub(super) fn overlay_recipe(
    prompt: &ChatPrompt,
    answer: &ChatAnswerKind,
) -> Result<AnswerRecipe, AnswerRefusal> {
    let ChatAnswerKind::Option { number } = answer else {
        return Err(AnswerRefusal::NotThisDialog);
    };
    let close = OVERLAYS
        .iter()
        .filter_map(|overlay| overlay.close.as_ref())
        .find(|close| close.label == prompt.subject)
        .ok_or(AnswerRefusal::NotThisDialog)?;
    if close_option(prompt) == Some(*number) {
        let key = match close.key {
            CloseKey::Q => Key::Text("q".to_owned()),
            CloseKey::Esc => Key::Esc,
        };
        return Ok(one_step(vec![key], close.expect.clone()));
    }
    if close.label != REWIND_TITLE {
        return Err(AnswerRefusal::NotThisDialog);
    }
    rewind_answer(prompt, *number)
}

/// The number of the option a prompt offers as its Close: the last one,
/// labelled [`CLOSE_LABEL`]. A message row may read `Close` too, and is no
/// Close.
fn close_option(prompt: &ChatPrompt) -> Option<u32> {
    prompt
        .options
        .last()
        .filter(|option| option.label == CLOSE_LABEL)
        .map(|option| option.number)
}

/// The keys that pick option `number` of a Rewind prompt: the arrows to its
/// row, waiting for the cursor there, then Enter, waiting for the screen to
/// move on. Digits are never typed on Rewind: they are unmeasured on both of
/// its screens.
fn rewind_answer(prompt: &ChatPrompt, number: u32) -> Result<AnswerRecipe, AnswerRefusal> {
    let mut steps: Vec<RecipeStep> = cursor_move(prompt, number)?.into_iter().collect();
    steps.push(RecipeStep {
        keys: vec![Key::Enter],
        expect: ScreenExpect::Any,
    });
    Ok(AnswerRecipe { steps })
}
