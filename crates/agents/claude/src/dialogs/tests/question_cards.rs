//! Question cards: tall, wrapped and vim-mode ones, wrapped paths, and the
//! recipes that answer them.

use agent_api::{AnswerRefusal, Key, RecipeStep, ScreenExpect};
use protocol::{ChatAnswerKind, ChatOption, ChatPromptKind, ChatScreen, ComposerState};

use super::support::{ask, labels, question, rows, rule};
use crate::dialogs::recipes::field_rows;
use crate::dialogs::review::review_body;
use crate::dialogs::wrap::is_path_token;
use crate::dialogs::{TYPE_SOMETHING, read, recipe};

/// A question taller than its grid, as Claude Code 2.1.319 draws it at
/// 100x24: the rule over its tab bar and the bar itself have scrolled off
/// the top, so only the question's rows and its options are in view.
#[test]
fn a_question_taller_than_the_grid_reads_without_its_bar() {
    let mut screen = rows(&[
        "",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike no?",
        "",
        "❯ 1. An option label of some length 1",
        "     delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo",
        "     charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alph?",
        "  2. An option label of some length 2",
        "     golf hotel india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo",
        "     foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo charlie del?",
        "  3. An option label of some length 3",
        "     juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel",
        "     india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot g?",
        "  4. An option label of some length 4",
        "     mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo",
        "     lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india j?",
        "  5. Type something.",
    ]);
    screen.push("─".repeat(100));
    screen.extend(rows(&[
        "  6. Chat about this",
        "",
        "Enter to select · ↑/↓ to navigate · Esc to cancel",
    ]));
    let screen = read(&screen);
    assert_eq!(screen.composer, ComposerState::Dialog);
    let prompt = screen.prompt.as_ref().expect("a question prompt");
    assert_eq!(prompt.kind, ChatPromptKind::Question);
    assert!(prompt.questions.is_empty(), "the dialog has no bar to read");
    assert!(
        prompt.subject.ends_with("kilo lima mike no?"),
        "the visible rows are the question's end: {}",
        prompt.subject
    );
    assert_eq!(
        labels(&screen),
        [
            (1, "An option label of some length 1".to_owned()),
            (2, "An option label of some length 2".to_owned()),
            (3, "An option label of some length 3".to_owned()),
            (4, "An option label of some length 4".to_owned()),
            (5, "Type something".to_owned()),
        ]
    );
}

/// The same tall question at 40 columns, where Claude Code wraps its
/// footer onto a second row: the `Esc` ends the first row and `to cancel`
/// starts the next, and the barless dialog still reads.
#[test]
fn a_tall_question_whose_footer_wraps_at_40_columns_reads_without_its_bar() {
    let mut screen = rows(&[
        "",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike no?",
        "",
        "❯ 1. An option label of some length 1",
        "     delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo",
        "     charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alph?",
        "  2. An option label of some length 2",
        "     golf hotel india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo",
        "     foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo charlie del?",
        "  3. An option label of some length 3",
        "     juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel",
        "     india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot g?",
        "  4. An option label of some length 4",
        "     mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo",
        "     lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india j?",
        "  5. Type something.",
    ]);
    screen.push("─".repeat(100));
    screen.extend(rows(&[
        "  6. Chat about this",
        "",
        "Enter to select · ↑/↓ to navigate · Esc",
        "to cancel",
    ]));
    let screen = read(&screen);
    assert_eq!(screen.composer, ComposerState::Dialog);
    let prompt = screen.prompt.as_ref().expect("a question prompt");
    assert!(prompt.questions.is_empty(), "the dialog has no bar to read");
    assert_eq!(
        labels(&screen),
        [
            (1, "An option label of some length 1".to_owned()),
            (2, "An option label of some length 2".to_owned()),
            (3, "An option label of some length 3".to_owned()),
            (4, "An option label of some length 4".to_owned()),
            (5, "Type something".to_owned()),
        ]
    );
}

/// The same tall question at 48 columns, where the first footer row ends
/// `… · Esc to` and the second brings `cancel`.
#[test]
fn a_tall_question_whose_footer_wraps_at_48_columns_reads_without_its_bar() {
    let mut screen = rows(&[
        "",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike no?",
        "",
        "❯ 1. An option label of some length 1",
        "     delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo",
        "     charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alph?",
        "  2. An option label of some length 2",
        "     golf hotel india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo",
        "     foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo charlie del?",
        "  3. An option label of some length 3",
        "     juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel",
        "     india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot g?",
        "  4. An option label of some length 4",
        "     mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo",
        "     lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india j?",
        "  5. Type something.",
    ]);
    screen.push("─".repeat(100));
    screen.extend(rows(&[
        "  6. Chat about this",
        "",
        "Enter to select · ↑/↓ to navigate · Esc to",
        "cancel",
    ]));
    let screen = read(&screen);
    assert_eq!(screen.composer, ComposerState::Dialog);
    let prompt = screen.prompt.as_ref().expect("a question prompt");
    assert!(prompt.questions.is_empty(), "the dialog has no bar to read");
    assert_eq!(
        labels(&screen),
        [
            (1, "An option label of some length 1".to_owned()),
            (2, "An option label of some length 2".to_owned()),
            (3, "An option label of some length 3".to_owned()),
            (4, "An option label of some length 4".to_owned()),
            (5, "Type something".to_owned()),
        ]
    );
}

/// A multi-question card's footer wrapped the same way: its first row
/// keeps `Tab`, so the barless dialog stays unread.
#[test]
fn a_tall_multi_question_footer_that_wraps_stays_unread() {
    let mut screen = rows(&[
        "",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha",
        "│ bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike no?",
        "",
        "❯ 1. An option label of some length 1",
        "     delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo",
        "     charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa alph?",
        "  2. An option label of some length 2",
        "     golf hotel india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo",
        "     foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo charlie del?",
        "  3. An option label of some length 3",
        "     juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel",
        "     india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot g?",
        "  4. An option label of some length 4",
        "     mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo",
        "     lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india j?",
        "  5. Type something.",
    ]);
    screen.push("─".repeat(100));
    screen.extend(rows(&[
        "  6. Chat about this",
        "",
        "Enter to select · Tab/Arrow keys to navigate · Esc",
        "to cancel",
    ]));
    assert!(
        read(&screen).prompt.is_none(),
        "a wrapped multi-question footer stays unread"
    );
}

/// A multi-question card whose bar and the rows above it have scrolled
/// off the top: its footer still names `Tab`, so it stays unread without
/// its bar.
#[test]
fn a_multi_question_card_without_its_bar_reads_no_prompt() {
    let wide = rule();
    let screen = read(&rows(&[
        "Which function should be added to calc.py next?",
        "",
        "❯ 1. sub",
        "     Subtraction: returns a - b",
        "  2. div",
        "     Division: returns a / b (needs a decision on division by zero)",
        "  3. pow",
        "     Exponentiation: returns a ** b",
        "  4. Type something.",
        wide.as_str(),
        "  5. Chat about this",
        "",
        "Enter to select · Tab/Arrow keys to navigate · Esc to cancel",
    ]));
    assert!(
        screen.prompt.is_none(),
        "a multi-question card stays unread without its bar"
    );
}

/// A reply that quotes a dialog's footer in the transcript, above an
/// idle input box: a footer alone is not a question.
#[test]
fn a_quoted_question_footer_in_an_idle_transcript_reads_no_question() {
    let mut screen = rows(&[
        "A reply that quotes a dialog:",
        "",
        "  1. Numbered point",
        "  2. Another",
        "",
        "Enter to select · ↑/↓ to navigate · Esc to cancel",
    ]);
    screen.push(rule());
    screen.extend(rows(&["❯", ""]));
    screen.push(rule());
    screen.extend(rows(&["? for shortcuts"]));
    let screen = read(&screen);
    assert!(screen.prompt.is_none(), "a quoted footer is not a dialog");
    assert_eq!(screen.composer, ComposerState::Ready);
}

/// The same quoted footer with a bash-mode input box under it: the box
/// draws `!` where the cursor goes, and is still a box, so the footer was
/// quoted.
#[test]
fn a_quoted_question_footer_above_a_bash_mode_box_reads_no_question() {
    let mut screen = rows(&[
        "❯ quote the dialog footer",
        "",
        "A reply that quotes a dialog:",
        "",
        "  1. First point",
        "  2. Second point",
        "",
    ]);
    screen.push(rule());
    screen.extend(rows(&[
        "  9. Chat about this",
        "",
        "Enter to select · ↑/↓ to navigate · Esc to cancel",
    ]));
    screen.push(rule());
    screen.extend(rows(&["!", ""]));
    screen.push(rule());
    screen.extend(rows(&["! for shell mode"]));
    let screen = read(&screen);
    assert!(screen.prompt.is_none(), "a quoted footer is not a dialog");
    assert_eq!(screen.composer, ComposerState::Ready);
}

/// A select list's footer says `Esc to go back`, not `Esc to cancel`, so
/// it is not a question.
#[test]
fn a_select_list_whose_esc_goes_back_reads_no_question() {
    let screen = read(&rows(&[
        "Select a folder",
        "",
        "❯ 1. repo",
        "  2. scratch",
        "",
        "Enter to select · Esc to go back",
    ]));
    assert!(
        screen.prompt.is_none(),
        "a select list's footer is not a question's"
    );
}

/// A single question one row taller than its grid: only the rule over
/// its tab bar has scrolled off, so the bar is the grid's first row and
/// is not part of the question's text.
#[test]
fn a_question_with_only_its_top_rule_cut_off_reads_its_text() {
    let mut screen = rows(&[
        " ☐ Colour",
        "",
        "Which colour should the badge use?",
        "",
        "❯ 1. Red",
        "  2. Blue",
        "  3. Type something.",
    ]);
    screen.push(rule());
    screen.extend(rows(&[
        "  4. Chat about this",
        "",
        "Enter to select · ↑/↓ to navigate · Esc to cancel",
    ]));
    let screen = read(&screen);
    assert_eq!(screen.composer, ComposerState::Dialog);
    let prompt = screen.prompt.as_ref().expect("a question prompt");
    assert_eq!(prompt.subject, "Which colour should the badge use?");
    assert!(
        prompt.questions.is_empty(),
        "the bar is not read without its rule"
    );
}

/// With the vim editor mode on, the cursor on `Type something` heads the
/// footer with `-- INSERT --` and drops its `Esc to cancel`, as Claude
/// Code 2.1.322 draws it; the question still reads, with its bar and
/// without it.
#[test]
fn a_question_in_vim_insert_mode_reads_its_options() {
    let dialog = rows(&[
        "Which color?",
        "",
        "  1. Red",
        "     Pick red.",
        "  2. Blue",
        "     Pick blue.",
        "❯ 3. Type something.",
        &rule(),
        "  4. Chat about this",
        "",
        "-- INSERT -- · Enter to select · ↑/↓ to navigate · ctrl+g to edit in Notepad",
    ]);
    let mut with_bar = vec![rule(), " ☐ Color".to_owned(), String::new()];
    with_bar.extend(dialog.iter().cloned());
    for (name, screen) in [("with bar", with_bar), ("without bar", dialog)] {
        let screen = read(&screen);
        assert_eq!(screen.composer, ComposerState::Dialog, "{name}");
        let prompt = screen.prompt.as_ref().expect("a question prompt");
        assert_eq!(prompt.subject, "Which color?", "{name}");
        assert_eq!(
            labels(&screen)[..2],
            [(1, "Red".to_owned()), (2, "Blue".to_owned())],
            "{name}"
        );
    }
}

/// A narrow pane wraps the vim insert mode's footer: at 30 columns its
/// head row ends at `Enter to select`, its tail on the rows under it,
/// and the question still reads with its options.
#[test]
fn a_vim_question_wrapped_at_30_columns_reads_its_options() {
    let dialog = rows(&[
        "Which shape?",
        "",
        "  1. Square",
        "     Pick square.",
        "  2. Circle",
        "     Pick circle.",
        "❯ 3. Type something.",
        "──────────────────────────────",
        "  4. Chat about this",
        "",
        "-- INSERT -- · Enter to select",
        "· ↑/↓ to navigate · ctrl+g to",
        "edit in Notepad",
    ]);
    let mut with_bar = vec![rule(), " ☐ Shape".to_owned(), String::new()];
    with_bar.extend(dialog.iter().cloned());
    for (name, screen) in [("with bar", with_bar), ("without bar", dialog)] {
        let screen = read(&screen);
        assert_eq!(screen.composer, ComposerState::Dialog, "{name}");
        let prompt = screen.prompt.as_ref().expect("a question prompt");
        assert_eq!(prompt.subject, "Which shape?", "{name}");
        assert_eq!(
            labels(&screen)[..2],
            [(1, "Square".to_owned()), (2, "Circle".to_owned())],
            "{name}"
        );
    }
}

/// At 24 columns the head row ends at `Enter to`, its `select` opening
/// the wrapped row under it, and the question still reads.
#[test]
fn a_vim_question_wrapped_at_24_columns_reads_its_options() {
    let dialog = rows(&[
        "Which shape?",
        "",
        "  1. Square",
        "     Pick square.",
        "  2. Circle",
        "     Pick circle.",
        "❯ 3. Type something.",
        "────────────────────────",
        "  4. Chat about this",
        "",
        "-- INSERT -- · Enter to",
        "select · ↑/↓ to navigate",
        "· ctrl+g to edit in",
        "Notepad",
    ]);
    let mut with_bar = vec![rule(), " ☐ Shape".to_owned(), String::new()];
    with_bar.extend(dialog.iter().cloned());
    for (name, screen) in [("with bar", with_bar), ("without bar", dialog)] {
        let screen = read(&screen);
        assert_eq!(screen.composer, ComposerState::Dialog, "{name}");
        let prompt = screen.prompt.as_ref().expect("a question prompt");
        assert_eq!(prompt.subject, "Which shape?", "{name}");
        assert_eq!(
            labels(&screen)[..2],
            [(1, "Square".to_owned()), (2, "Circle".to_owned())],
            "{name}"
        );
    }
}

#[test]
fn a_description_wrapped_over_two_rows_is_joined() {
    let screen = read(&ask(&[
        "❯ 1. sub",
        "     Subtraction: returns a - b, and",
        "     raises on overflow",
        "  2. Type something.",
    ]));
    assert_eq!(screen.composer, ComposerState::Dialog);
    let prompt = screen.prompt.expect("a question prompt");
    assert_eq!(prompt.kind, ChatPromptKind::Question);
    assert_eq!(prompt.subject, "Which tests?");
    assert_eq!(prompt.body, "");
    assert_eq!(
        prompt.options[0].description.as_deref(),
        Some("Subtraction: returns a - b, and raises on overflow")
    );
    assert_eq!(prompt.options[1].label, "Type something");
    assert_eq!(prompt.options[1].description, None);
}

#[test]
fn a_question_wrapped_over_two_rows_keeps_every_row() {
    let mut screen = vec![rule()];
    screen.extend(rows(&[
        "←  ☐ Next fn  ☐ Tests  ✔ Submit  →",
        "",
        "Which tests should run before the release goes out to the",
        "users on the beta channel?",
        "",
        "❯ 1. sub",
        "     Subtraction",
        "  2. Type something.",
    ]));
    screen.push(rule());
    screen.extend(rows(&[
        "  9. Chat about this",
        "",
        "Enter to select · Tab/Arrow keys to navigate · Esc to cancel",
    ]));
    let prompt = question(&screen);
    assert_eq!(
        prompt.subject,
        "Which tests should run before the release goes out to the users on the beta channel?"
    );
    assert_eq!(
        labels(&read(&screen)),
        [(1, "sub".to_owned()), (2, "Type something".to_owned())]
    );
    assert_eq!(
        prompt.options[0].description.as_deref(),
        Some("Subtraction")
    );
}

/// A question card `width` columns wide: its rule and tab bar, the
/// `question` rows, the `options` rows, its inner rule and its footer.
fn card(width: usize, question: &[&str], options: &[&str]) -> Vec<String> {
    for row in question.iter().chain(options) {
        assert!(row.chars().count() <= width, "{row:?} fits the card");
    }
    let rule = "─".repeat(width);
    let mut screen = vec![rule.clone()];
    screen.extend(rows(&["←  ☐ Next fn  ☐ Tests  ✔ Submit  →", ""]));
    screen.extend(rows(question));
    screen.push(String::new());
    screen.extend(rows(options));
    screen.push(rule);
    screen.extend(rows(&[
        "  9. Chat about this",
        "",
        "Enter to select · Tab/Arrow keys to navigate · Esc to cancel",
    ]));
    screen
}

#[test]
fn a_path_wrapped_mid_segment_joins_without_a_space() {
    let upper = "See X:\\dev\\rustling-tulip\\city-142-ui-mo";
    assert_eq!(upper.chars().count(), 40, "the row fills the card");
    let screen = card(
        40,
        &[upper, "cks.tmp\\x.md now?"],
        &["❯ 1. Yes", "  2. Type something."],
    );
    assert_eq!(
        question(&screen).subject,
        "See X:\\dev\\rustling-tulip\\city-142-ui-mocks.tmp\\x.md now?"
    );
}

#[test]
fn a_url_wrapped_at_the_row_end_joins_without_a_space() {
    let upper = "see https://example.com/very/long/pa";
    let width = upper.chars().count();
    let screen = card(
        width,
        &[upper, "th/page.html"],
        &["❯ 1. Yes", "  2. Type something."],
    );
    assert_eq!(
        question(&screen).subject,
        "see https://example.com/very/long/path/page.html"
    );
}

#[test]
fn a_path_on_a_short_row_keeps_the_space() {
    let options = ["❯ 1. Yes", "  2. Type something."];
    let full = "Then open the old notes at C:\\a\\b.md and";
    assert_eq!(full.chars().count(), 40, "the row fills the card");
    for (upper, joined) in [
        ("Open C:\\a\\b.md and", "Open C:\\a\\b.md and then save"),
        (full, "Then open the old notes at C:\\a\\b.md and then save"),
        ("Keep C:\\a\\b.md", "Keep C:\\a\\b.md then save"),
    ] {
        let screen = card(40, &[upper, "then save"], &options);
        assert_eq!(question(&screen).subject, joined, "{upper:?}");
    }
}

#[test]
fn a_short_path_ending_a_full_row_keeps_its_space() {
    let upper = "Should I archive the notes at C:\\a\\b.md";
    assert_eq!(
        upper.chars().count(),
        39,
        "the row fills the card within one cell"
    );
    let screen = card(40, &[upper, "now?"], &["❯ 1. Yes", "  2. Type something."]);
    assert_eq!(
        question(&screen).subject,
        "Should I archive the notes at C:\\a\\b.md now?"
    );
}

#[test]
fn a_review_row_ending_in_a_short_path_keeps_its_space() {
    let upper = " ● Should I archive the old notes in X:\\dev\\a\\notes.md";
    assert_eq!(upper.chars().count(), 54, "the row fills the dialog");
    let body = review_body(&rows(&[upper, "   first?", "   → Yes"]), 54);
    assert_eq!(
        body,
        "Should I archive the old notes in X:\\dev\\a\\notes.md first? -> Yes"
    );
}

#[test]
fn an_option_description_wrapped_mid_path_joins_without_a_space() {
    let upper = "     See X:\\dev\\rustling-tulip\\city-1-mo";
    assert_eq!(upper.chars().count(), 40, "the row fills the card");
    let screen = read(&ask(&[
        "❯ 1. sub",
        upper,
        "     cks.tmp\\x.md",
        "  2. Type something.",
    ]));
    let prompt = screen.prompt.expect("a question prompt");
    assert_eq!(
        prompt.options[0].description.as_deref(),
        Some("See X:\\dev\\rustling-tulip\\city-1-mocks.tmp\\x.md")
    );
}

#[test]
fn a_full_width_row_ending_in_and_or_keeps_its_space() {
    let body = review_body(&rows(&[" ● see and/or", "   more text"]), 11);
    assert_eq!(body, "see and/or more text ->");
}

#[test]
fn is_path_token_reads_paths_and_addresses_but_not_prose() {
    for path in [
        "/usr/bin",
        "./a",
        "../a",
        "~/a",
        "a/b/c",
        "C:\\x",
        "https://x.y/z",
        "docs\\a",
    ] {
        assert!(is_path_token(path), "{path:?} is a path or web address");
    }
    for prose in ["and/or", "yes/no", "a/b", "path/."] {
        assert!(!is_path_token(prose), "{prose:?} is prose");
    }
}

#[test]
fn a_long_relative_path_split_after_its_first_segment_rejoins() {
    let upper = "Should I archive the old notes in docs/p";
    assert_eq!(upper.chars().count(), 40, "the row fills the card");
    let screen = card(
        41,
        &[upper, "lans/archive/native-client-parity.md now?"],
        &["❯ 1. Yes", "  2. Type something."],
    );
    assert_eq!(
        question(&screen).subject,
        "Should I archive the old notes in docs/plans/archive/native-client-parity.md now?"
    );
}

#[test]
fn a_url_split_inside_its_scheme_rejoins() {
    let body = review_body(&rows(&[" ● see https:/", "   /example.com/a/b/c"]), 15);
    assert_eq!(body, "see https://example.com/a/b/c ->");
}

#[test]
fn chat_about_this_is_not_an_option() {
    let screen = read(&ask(&["❯ 1. sub", "  2. div", "  3. Type something."]));
    assert_eq!(
        labels(&screen),
        [
            (1, "sub".to_owned()),
            (2, "div".to_owned()),
            (3, "Type something".to_owned()),
        ]
    );
}

#[test]
fn a_lone_short_rule_row_is_not_a_rule() {
    let wide = format!("  {}", rule());
    let mut screen = vec![wide.clone()];
    screen.extend(rows(&[
        "  ──",
        "  ←  ☐ Next fn  ☒ Tests  ✔ Submit  →",
        "",
        "  Which function?",
        "",
        "  ❯ 1. sub",
        "       Subtraction",
        "    2. Type something.",
    ]));
    screen.push(wide);
    screen.extend(rows(&[
        "  ──",
        "    3. Chat about this",
        "",
        "  Enter to select · Tab/Arrow keys to navigate · Esc to cancel",
    ]));
    let screen = read(&screen);
    assert_eq!(
        labels(&screen),
        [(1, "sub".to_owned()), (2, "Type something".to_owned())]
    );
    let prompt = screen.prompt.expect("a question prompt");
    assert_eq!(prompt.subject, "Which function?");
    assert_eq!(
        prompt.options[0].description.as_deref(),
        Some("Subtraction")
    );
    assert_eq!(prompt.cursor, Some(1));
    let tabs: Vec<(&str, bool, bool)> = prompt
        .questions
        .iter()
        .map(|tab| (tab.label.as_str(), tab.answered, tab.current))
        .collect();
    assert_eq!(tabs, [("Next fn", false, true), ("Tests", true, false)]);
}

#[test]
fn a_multi_select_with_the_cursor_on_next_has_no_cursor() {
    let screen = read(&ask(&[
        "  1. [✔] add",
        "         Unit tests for add",
        "  2. [ ] mul",
        "  3. [✔] fuzz tests",
        "❯    Next",
    ]));
    assert_eq!(
        labels(&screen),
        [
            (1, "add".to_owned()),
            (2, "mul".to_owned()),
            (3, "fuzz tests".to_owned()),
        ]
    );
    let prompt = screen.prompt.expect("a question prompt");
    assert!(prompt.multi);
    assert_eq!(prompt.cursor, None);
    let ticked: Vec<bool> = prompt
        .options
        .iter()
        .map(|option| option.selected)
        .collect();
    assert_eq!(ticked, [true, false, true]);
    assert_eq!(
        prompt.options[0].description.as_deref(),
        Some("Unit tests for add")
    );
}

#[test]
fn submit_moves_down_from_the_cursor_to_next() {
    let prompt = question(&ask(&[
        "  1. [ ] a",
        "❯ 2. [ ] b",
        "  3. [ ] c",
        "  4. [ ] d",
        "  5. [ ] Type something",
        "     Next",
    ]));
    let steps = recipe(&prompt, &ChatAnswerKind::Submit)
        .expect("a recipe")
        .steps;
    assert_eq!(
        steps,
        [
            RecipeStep {
                keys: vec![Key::Down; 4],
                expect: ScreenExpect::SameDialog,
            },
            RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::Any,
            },
        ]
    );
}

#[test]
fn type_something_with_the_cursor_on_its_row_only_types() {
    let prompt = question(&ask(&["  1. sub", "  2. div", "❯ 3. Type something."]));
    let answer = ChatAnswerKind::TypeSomething {
        text: "x".to_owned(),
    };
    let steps = recipe(&prompt, &answer).expect("a recipe").steps;
    assert_eq!(
        steps,
        [
            RecipeStep {
                keys: vec![Key::Text("A".to_owned())],
                expect: ScreenExpect::SameDialogMayStay,
            },
            RecipeStep {
                keys: vec![Key::Backspace],
                expect: ScreenExpect::SameDialogMayStay,
            },
            RecipeStep {
                keys: vec![Key::Text("x".to_owned())],
                expect: ScreenExpect::FieldReads(3, "x".to_owned()),
            },
            RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::Any,
            },
        ]
    );
}

/// A vim editor mode reads raw keys as commands in NORMAL mode, so the
/// answer types `A` and a Backspace to enter INSERT before the text.
#[test]
fn a_typed_answer_enters_vims_insert_mode_first() {
    let prompt = question(&ask(&["❯ 1. sub", "  2. div", "  3. Type something."]));
    let answer = ChatAnswerKind::TypeSomething {
        text: "x".to_owned(),
    };
    let steps = recipe(&prompt, &answer).expect("a recipe").steps;
    assert_eq!(
        steps,
        [
            RecipeStep {
                keys: vec![Key::Down, Key::Down],
                expect: ScreenExpect::OptionSelected(3),
            },
            RecipeStep {
                keys: vec![Key::Text("A".to_owned())],
                expect: ScreenExpect::SameDialogMayStay,
            },
            RecipeStep {
                keys: vec![Key::Backspace],
                expect: ScreenExpect::SameDialogMayStay,
            },
            RecipeStep {
                keys: vec![Key::Text("x".to_owned())],
                expect: ScreenExpect::FieldReads(3, "x".to_owned()),
            },
            RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::Any,
            },
        ]
    );
}

/// The rows a `Type something` field's text is drawn on: none for its
/// label, one for a short answer, and for a wrapped one its first row and
/// as many more as its continuation needs at the shortest a row can be.
#[test]
fn a_fields_rows_count_its_drawn_text() {
    let field = |label: &str, description: Option<&str>| ChatOption {
        number: 3,
        label: label.to_owned(),
        description: description.map(str::to_owned),
        selected: false,
    };
    assert_eq!(field_rows(&field(TYPE_SOMETHING, None)), 0);
    assert_eq!(field_rows(&field("Teal  ✔", None)), 1);
    let row = "going a very long answer that keeps going";
    assert_eq!(field_rows(&field(row, Some("going on"))), 2);
    assert_eq!(field_rows(&field(row, Some(&format!("{row} {row}")))), 4);
}

/// On a multi-select question the text ticks the field and the answer
/// stops there, with no Enter, which would untick it: Up moves off the
/// field so the other options' digits tick them, and Submit moves on.
#[test]
fn a_typed_multi_select_answer_ticks_its_box_and_leaves_the_field() {
    let prompt = question(&ask(&[
        "❯ 1. [ ] add",
        "  2. [ ] mul",
        "  3. [ ] Type something",
        "     Next",
    ]));
    assert!(prompt.multi);
    let answer = ChatAnswerKind::TypeSomething {
        text: "x".to_owned(),
    };
    let keys: Vec<(Vec<Key>, ScreenExpect)> = recipe(&prompt, &answer)
        .expect("a recipe")
        .steps
        .into_iter()
        .map(|step| (step.keys, step.expect))
        .collect();
    assert_eq!(
        keys,
        [
            (vec![Key::Down, Key::Down], ScreenExpect::OptionSelected(3)),
            (
                vec![Key::Text("A".to_owned())],
                ScreenExpect::SameDialogMayStay
            ),
            (vec![Key::Backspace], ScreenExpect::SameDialogMayStay),
            (
                vec![Key::Text("x".to_owned())],
                ScreenExpect::FieldReads(3, "x".to_owned())
            ),
            (vec![Key::Up], ScreenExpect::OptionSelected(2)),
        ]
    );
}

/// The `Submit` row under a card's last multi-select question, like its
/// `Next` row, is no option's description.
#[test]
fn a_last_questions_submit_row_is_not_a_description() {
    let prompt = question(&ask(&[
        "❯ 1. [ ] add",
        "  2. [✔] fuzz tests",
        "     Submit",
    ]));
    assert_eq!(prompt.options[1].label, "fuzz tests");
    assert_eq!(prompt.options[1].description, None);
}

#[test]
fn a_digit_is_refused_while_the_cursor_is_on_type_something() {
    let prompt = question(&ask(&["  1. sub", "  2. div", "❯ 3. Type something."]));
    assert_eq!(
        recipe(&prompt, &ChatAnswerKind::Option { number: 2 }),
        Err(AnswerRefusal::NotThisDialog)
    );
}

#[test]
fn a_thousand_empty_rows_read_as_unknown() {
    let empty = vec![String::new(); 1000];
    assert_eq!(
        read(&empty),
        ChatScreen {
            composer: ComposerState::Unknown,
            prompt: None,
        }
    );
}
