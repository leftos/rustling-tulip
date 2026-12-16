//! The input box: suggestions, drafts beside the side panel, and the spinner.

use protocol::{ChatScreen, ComposerState};

use super::support::{boxed, draft_of, rows};
use crate::dialogs::composer::spinner_above;
use crate::dialogs::{read, read_styled, read_view, read_view_styled};

/// The text the suggestion capture's box shows after its prompt.
const SUGGESTION: &str = "write todo.py";

/// An input box after a finished turn whose prompt row holds `text`, as
/// the suggestion captures draw it, and the rows' dim cells: `text`
/// drawn dim when `dim`, else none.
fn styled_box(text: &str, dim: bool) -> (Vec<String>, Vec<String>) {
    let line = format!("❯ {text}");
    let screen = boxed(&["✻ Cogitated for 1s · done 10:53 PM"], &[&line]);
    let dim_rows = screen
        .iter()
        .map(|row| {
            if dim && *row == line {
                format!("  {text}")
            } else {
                String::new()
            }
        })
        .collect();
    (screen, dim_rows)
}

#[test]
fn a_dim_suggestion_reads_as_a_suggestion_and_no_draft() {
    let (screen, dim) = styled_box(SUGGESTION, true);
    assert_eq!(
        read_styled(&screen, &dim),
        ChatScreen {
            composer: ComposerState::Suggestion {
                text: SUGGESTION.to_owned()
            },
            prompt: None,
        }
    );
    assert_eq!(read_view_styled(&screen, &dim).box_first_line, None);
}

/// `text`, which takes `cells` cells, then a side panel's edge at cell 70.
fn beside_panel(text: &str, cells: usize) -> String {
    format!("{text}{}│ notes2.md", " ".repeat(70 - cells))
}

/// `screen`, whose rows take one cell per character, with a side panel
/// drawn right of it.
fn with_panel(screen: &[String]) -> Vec<String> {
    screen
        .iter()
        .map(|row| beside_panel(row, row.chars().count()))
        .collect()
}

#[test]
fn a_wide_character_left_of_the_panel_still_finds_it() {
    let mut screen = with_panel(&boxed(&["✻ Cogitated for 1s · done 10:53 PM"], &["❯ "]));
    screen.insert(0, beside_panel("● ✅ Done", 9));
    screen.insert(1, beside_panel("● cafe\u{301} open", 11));
    assert_eq!(read(&screen).composer, ComposerState::Ready);
}

#[test]
fn a_dim_suggestion_beside_the_panel_reads_as_a_suggestion() {
    let (screen, dim) = styled_box(SUGGESTION, true);
    let screen = with_panel(&screen);
    assert_eq!(
        read_styled(&screen, &dim).composer,
        ComposerState::Suggestion {
            text: SUGGESTION.to_owned()
        }
    );
    assert_eq!(read_view_styled(&screen, &dim).box_first_line, None);
}

#[test]
fn a_draft_beside_the_panel_reads_back() {
    let (screen, _) = styled_box("fix the build", false);
    let screen = with_panel(&screen);
    assert_eq!(
        draft_of(&screen).map(|draft| draft.text),
        Some("fix the build".to_owned())
    );
}

/// `dim` with the character at `column` of its one dim row blanked: a
/// cell drawn not dim.
fn undimmed(mut dim: Vec<String>, column: usize) -> Vec<String> {
    let row = dim
        .iter_mut()
        .find(|row| !row.is_empty())
        .expect("the box has a dim row");
    *row = row
        .chars()
        .enumerate()
        .map(|(at, c)| if at == column { ' ' } else { c })
        .collect();
    dim
}

#[test]
fn a_suggestion_under_the_cursor_reads_as_a_suggestion() {
    // The agent's own cursor draws the suggestion's first cell not dim.
    let (screen, dim) = styled_box(SUGGESTION, true);
    let dim = undimmed(dim, 2);
    assert_eq!(
        read_styled(&screen, &dim).composer,
        ComposerState::Suggestion {
            text: SUGGESTION.to_owned()
        }
    );
    assert_eq!(read_view_styled(&screen, &dim).box_first_line, None);
}

#[test]
fn a_later_character_not_drawn_dim_reads_as_a_draft() {
    let (screen, dim) = styled_box(SUGGESTION, true);
    let dim = undimmed(dim, 3);
    assert_eq!(read_styled(&screen, &dim).composer, ComposerState::Draft);
    assert_eq!(
        read_view_styled(&screen, &dim).box_first_line.as_deref(),
        Some(SUGGESTION)
    );
    let (screen, dim) = styled_box("ok", false);
    assert_eq!(read_styled(&screen, &dim).composer, ComposerState::Draft);
}

#[test]
fn text_not_drawn_dim_reads_as_a_draft() {
    for typed in ["hello", "write todo.py and its tests", SUGGESTION] {
        let (screen, dim) = styled_box(typed, false);
        assert_eq!(
            read_styled(&screen, &dim).composer,
            ComposerState::Draft,
            "{typed}"
        );
        assert_eq!(
            read_view_styled(&screen, &dim).box_first_line.as_deref(),
            Some(typed)
        );
    }
}

#[test]
fn the_dim_try_placeholder_still_reads_ready() {
    let (screen, dim) = styled_box("Try \"fix typecheck errors\"", true);
    assert_eq!(read_styled(&screen, &dim).composer, ComposerState::Ready);
    assert_eq!(read_view_styled(&screen, &dim).box_first_line, None);
}

#[test]
fn the_unstyled_reading_of_a_suggestion_is_unchanged() {
    let (screen, _) = styled_box(SUGGESTION, true);
    assert_eq!(read(&screen).composer, ComposerState::Draft);
    assert_eq!(
        read_view(&screen).box_first_line.as_deref(),
        Some(SUGGESTION)
    );
}

#[test]
fn spinner_above_reads_a_task_subject_spinner() {
    let above = rows(&[
        "✽ Settings form: validate the fields, then run the tests… (5m 3s · ↓ 8.3k tokens)",
        "  ⎿  ◼ Settings form: validate the fields, then run the tests",
        "     ✔ Read the form and its tests",
        "     ✔ Add the port check",
        "     ✔ Add the host check; show errors inline",
        "     ✔ Update the form's docs (two pages)",
        "      … +2 completed",
        "",
    ]);
    assert!(spinner_above(&above));
}

#[test]
fn a_bare_bang_box_is_ready_and_a_bang_command_is_a_draft() {
    assert_eq!(read(&boxed(&[], &["!"])).composer, ComposerState::Ready);
    assert_eq!(read(&boxed(&[], &["! ls"])).composer, ComposerState::Draft);
}
