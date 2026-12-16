//! Reading a draft back from the input box, and clearing it.

use agent_api::{AnswerRefusal, DraftReading, Key, ScreenExpect};

use super::support::{draft_of, rows};
use crate::dialogs::clear_draft_recipe;

/// An input box `width` columns wide holding `body`, on a screen
/// `screen_rows` rows tall: blank rows above the box's top rule.
fn draft_box(width: usize, body: &[String], screen_rows: usize) -> Vec<String> {
    let rule = "─".repeat(width);
    let mut screen = vec![String::new(); screen_rows.saturating_sub(body.len() + 3)];
    screen.push(rule.clone());
    screen.extend(body.iter().cloned());
    screen.push(rule);
    screen.push("  ? for shortcuts".to_owned());
    screen
}

#[test]
fn a_draft_of_two_lines_keeps_its_break() {
    let screen = draft_box(
        40,
        &rows(&["❯ add a done command", "  then a list command"]),
        5,
    );
    let draft = draft_of(&screen).expect("a draft");
    assert_eq!(draft.text, "add a done command\nthen a list command");
    assert_eq!(draft.rows, 2);
}

#[test]
fn a_row_one_over_the_wrap_width_runs_on() {
    let long = "x".repeat(21);
    let first = format!("❯ {long}");
    let screen = draft_box(30, &rows(&[first.as_str(), "  items more"]), 5);
    assert_eq!(
        draft_of(&screen).expect("a draft").text,
        format!("{long} items more")
    );
}

#[test]
fn a_row_at_the_wrap_width_is_a_new_line() {
    let long = "x".repeat(21);
    let first = format!("❯ {long}");
    let screen = draft_box(30, &rows(&[first.as_str(), "  item more"]), 5);
    assert_eq!(
        draft_of(&screen).expect("a draft").text,
        format!("{long}\nitem more")
    );
}

#[test]
fn a_blank_row_inside_a_draft_stays_blank() {
    let screen = draft_box(40, &rows(&["❯ a", "", "  b"]), 6);
    let draft = draft_of(&screen).expect("a draft");
    assert_eq!(draft.text, "a\n\nb");
    assert_eq!(draft.rows, 3);
}

#[test]
fn a_draft_keeps_the_users_own_indentation() {
    let screen = draft_box(40, &rows(&["❯ fn x() {", "      y"]), 5);
    assert_eq!(draft_of(&screen).expect("a draft").text, "fn x() {\n    y");
}

#[test]
fn a_placeholder_is_no_draft() {
    let screen = draft_box(40, &rows(&["❯ Try \"fix the tests\""]), 4);
    assert_eq!(draft_of(&screen), None);
}

#[test]
fn an_empty_box_is_no_draft() {
    let screen = draft_box(40, &rows(&["❯"]), 4);
    assert_eq!(draft_of(&screen), None);
}

#[test]
fn bash_mode_is_no_draft() {
    let screen = draft_box(40, &rows(&["! ls -la"]), 4);
    assert_eq!(draft_of(&screen), None);
}

#[test]
fn an_image_placeholder_reads_as_pasted() {
    let screen = draft_box(40, &rows(&["❯ [Image #1] what colour"]), 4);
    assert!(draft_of(&screen).expect("a draft").pasted);
}

#[test]
fn a_tall_box_may_show_only_its_end() {
    // 40 rows of screen: the box may show 15 of them.
    assert!(!whole_of(&draft_lines(15), 40));
    assert!(whole_of(&draft_lines(14), 40));
    // Its last row blank still counts towards the box's height.
    let mut blank_tail = draft_lines(14);
    blank_tail.push(String::new());
    assert_eq!(rows_of(&blank_tail, 40), 15);
    assert!(!whole_of(&blank_tail, 40));
    // 24 rows: the box's own cap, 7, is the lower of the two.
    assert!(!whole_of(&draft_lines(7), 24));
    assert!(whole_of(&draft_lines(6), 24));
    // 10 rows: the cap never drops under 3.
    assert!(!whole_of(&draft_lines(3), 10));
    assert!(whole_of(&draft_lines(2), 10));
}

/// A box's rows holding `text_rows` lines of text, the cursor on the
/// first.
fn draft_lines(text_rows: usize) -> Vec<String> {
    std::iter::once("❯ line 1".to_owned())
        .chain((2..=text_rows).map(|n| format!("  line {n}")))
        .collect()
}

/// Whether the box `body` holds in a screen `screen_rows` tall reads as
/// whole.
fn whole_of(body: &[String], screen_rows: usize) -> bool {
    draft_of(&draft_box(40, body, screen_rows))
        .expect("a draft")
        .whole
}

/// How many rows the box `body` holds in a screen `screen_rows` tall
/// reads as taking.
fn rows_of(body: &[String], screen_rows: usize) -> usize {
    draft_of(&draft_box(40, body, screen_rows))
        .expect("a draft")
        .rows
}

#[test]
fn clearing_three_rows_sends_eight_line_clears() {
    let draft = DraftReading {
        text: "a\nb\nc".to_owned(),
        pasted: false,
        whole: true,
        rows: 3,
    };
    let steps = clear_draft_recipe(&draft).expect("a recipe").steps;
    assert_eq!(steps.len(), 8);
    for step in &steps {
        assert_eq!(step.keys, vec![Key::ClearLine]);
        assert_eq!(step.expect, ScreenExpect::Any);
    }
}

#[test]
fn an_indented_row_is_never_a_wrap() {
    let screen = draft_box(30, &rows(&["❯ check the condition:", "      return"]), 5);
    assert_eq!(
        draft_of(&screen).expect("a draft").text,
        "check the condition:\n    return"
    );
}

#[test]
fn a_paste_split_across_rows_reads_as_pasted() {
    let screen = draft_box(44, &rows(&["❯ fix [Pasted", "  text #1 +4 lines] now"]), 5);
    let draft = draft_of(&screen).expect("a draft");
    assert_eq!(draft.text, "fix [Pasted\ntext #1 +4 lines] now");
    assert!(draft.pasted);
}

#[test]
fn only_a_draft_the_box_cannot_show_whole_is_refused_a_clear() {
    let pasted = DraftReading {
        text: String::new(),
        pasted: true,
        whole: true,
        rows: 1,
    };
    assert_eq!(
        clear_draft_recipe(&pasted).map(|recipe| recipe.steps.len()),
        Ok(4)
    );
    let scrolled = DraftReading {
        text: String::new(),
        pasted: false,
        whole: false,
        rows: 15,
    };
    assert_eq!(
        clear_draft_recipe(&scrolled),
        Err(AnswerRefusal::NotThisDialog)
    );
}

#[test]
fn a_draft_holding_pastes_and_an_image_is_cleared_line_by_line() {
    // Claude Code 2.1.326 drew these; five ctrl+u presses emptied the first,
    // three the second: a paste or image token goes with its line.
    let pasted = draft_box(
        120,
        &rows(&[
            "❯ typed line one",
            "  [Pasted text #4 +9 lines]",
            "  third [Pasted text #5 +9 lines] tail",
        ]),
        32,
    );
    let image = draft_box(
        120,
        &rows(&[
            "❯ look at [Image #7] and this",
            "  [Pasted text #8 +7 lines] end",
        ]),
        32,
    );
    for (screen, presses) in [(pasted, 8), (image, 6)] {
        let draft = draft_of(&screen).expect("a draft");
        assert!(draft.pasted && draft.whole, "{draft:?}");
        let steps = clear_draft_recipe(&draft)
            .expect("a pasted draft has a recipe")
            .steps;
        assert_eq!(steps.len(), presses);
        assert!(steps.iter().all(|step| step.keys == vec![Key::ClearLine]));
    }
}
