//! Heads up notices, whole, wrapped and clipped.

use protocol::{ChatPromptKind, ChatScreen, ComposerState};

use super::support::{boxed, labels};
use crate::dialogs::read;

/// A Heads up notice with the key row `keys`, over an empty box.
fn heads_up(keys: &str) -> Vec<String> {
    boxed(
        &[
            "                                     [-]",
            "✦ Heads up · A note says the drive gets",
            "  wiped nightly.",
            "",
            keys,
            "",
        ],
        &["❯"],
    )
}

#[test]
fn a_heads_up_reads_two_or_three_key_pairs() {
    let three = read(&heads_up(
        "  1: Learn more   2: Knew this already   0: Dismiss",
    ));
    assert_eq!(three.composer, ComposerState::Ready);
    assert_eq!(
        labels(&three),
        [
            (1, "Learn more".to_owned()),
            (2, "Knew this already".to_owned()),
            (0, "Dismiss".to_owned()),
        ]
    );
    let prompt = three.prompt.expect("a prompt");
    assert_eq!(prompt.kind, ChatPromptKind::HeadsUp);
    assert_eq!(
        prompt.subject,
        "Heads up · A note says the drive gets wiped nightly."
    );
    assert_eq!(prompt.body, "");
    assert_eq!(prompt.cursor, None);
    let two = read(&heads_up("  1: Understood   0: Dismiss"));
    assert_eq!(
        labels(&two),
        [(1, "Understood".to_owned()), (0, "Dismiss".to_owned())]
    );
}

/// The rows of `band` over an empty input box.
fn over_box(band: &[&str]) -> Vec<String> {
    let mut rows: Vec<String> = band.iter().map(|row| (*row).to_owned()).collect();
    rows.push("─".repeat(60));
    rows.push("❯ ".to_owned());
    rows.push("─".repeat(60));
    rows.push("  ⏵⏵ auto mode on (shift+tab to cycle)".to_owned());
    rows
}

/// The `(number, label)` of each option the screen in `rows` shows.
fn labels_of(rows: &[String]) -> Vec<(u32, String)> {
    read(rows)
        .prompt
        .map(|prompt| {
            prompt
                .options
                .iter()
                .map(|option| (option.number, option.label.clone()))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_heads_up_dismissed_step_reads_its_keys_at_every_wrap() {
    let keys: Vec<(u32, String)> = [
        (1, "That was helpful"),
        (2, "Not relevant"),
        (3, "Couldn’t understand"),
        (4, "Turn off suggestions"),
        (0, "Dismiss"),
    ]
    .map(|(number, label)| (number, label.to_owned()))
    .to_vec();
    for band in [
        &[
            "✦ Dismissed.   1: That was helpful   2: Not relevant   3: Couldn’t understand   4: Turn off suggestions   0: Dismiss",
        ][..],
        &[
            "✦ Dismissed.   1: That was helpful   2: Not relevant   3: Couldn’t understand   4: Turn off suggestions",
            "  0: Dismiss",
        ][..],
        &[
            "✦ Dismissed.   1: That was helpful   2: Not relevant   3: Couldn’t understand",
            "  4: Turn off suggestions   0: Dismiss",
        ][..],
        &[
            "✦ Dismissed.   1: That was helpful   2: Not relevant",
            "  3: Couldn’t understand   4: Turn off suggestions",
            "  0: Dismiss",
        ][..],
    ] {
        let rows = over_box(band);
        let screen = read(&rows);
        assert_eq!(screen.composer, ComposerState::Ready, "{band:?}");
        let prompt = screen.prompt.expect("the dismissed step is a prompt");
        assert_eq!(prompt.kind, ChatPromptKind::HeadsUp);
        assert_eq!(prompt.subject, "Dismissed.");
        assert_eq!(labels_of(&rows), keys, "{band:?}");
    }
    let after_explained =
        over_box(&["✦ Dismissed.   1: That was helpful   2: Didn’t understand   0: Dismiss"]);
    assert_eq!(
        labels_of(&after_explained),
        [
            (1, "That was helpful".to_owned()),
            (2, "Didn’t understand".to_owned()),
            (0, "Dismiss".to_owned())
        ]
    );
}

#[test]
fn a_heads_up_key_row_wrapped_to_one_pair_keeps_it() {
    let rows = over_box(&[
        "✦ Heads up · A note says the drive gets wiped.",
        "  1: Learn more   2: Knew this already",
        "  0: Dismiss",
    ]);
    assert_eq!(
        labels_of(&rows),
        [
            (1, "Learn more".to_owned()),
            (2, "Knew this already".to_owned()),
            (0, "Dismiss".to_owned())
        ]
    );
}

#[test]
fn a_heads_up_first_key_row_with_one_pair_keeps_it() {
    let rows = over_box(&[
        "✦ Heads up · A note says the drive gets wiped.",
        "",
        "  1: Understood",
        "  2: Chat in main session   0: Dismiss",
    ]);
    assert_eq!(
        labels_of(&rows),
        [
            (1, "Understood".to_owned()),
            (2, "Chat in main session".to_owned()),
            (0, "Dismiss".to_owned())
        ]
    );
    assert_eq!(
        read(&rows).prompt.expect("a prompt").subject,
        "Heads up · A note says the drive gets wiped."
    );
}

#[test]
fn a_heads_up_one_pair_key_row_with_no_blank_above_stays_out_of_the_subject() {
    let rows = over_box(&[
        "✦ Heads up · A note says the drive gets wiped.",
        "  1: Understood",
        "  2: Chat in main session   0: Dismiss",
    ]);
    assert_eq!(
        labels_of(&rows),
        [
            (1, "Understood".to_owned()),
            (2, "Chat in main session".to_owned()),
            (0, "Dismiss".to_owned())
        ]
    );
    assert_eq!(
        read(&rows).prompt.expect("a prompt").subject,
        "Heads up · A note says the drive gets wiped."
    );
}

#[test]
fn a_heads_up_with_every_pair_on_its_own_row_reads_them_all() {
    let rows = over_box(&[
        "✦ Heads up · A note says the drive gets wiped.",
        "",
        "  1: Understood",
        "  2: Chat in main session",
        "  0: Dismiss",
    ]);
    assert_eq!(
        labels_of(&rows),
        [
            (1, "Understood".to_owned()),
            (2, "Chat in main session".to_owned()),
            (0, "Dismiss".to_owned())
        ]
    );
}

#[test]
fn a_lone_pair_row_inside_the_text_is_not_the_key_row() {
    let rows = over_box(&[
        "✦ Heads up · A note",
        "  1: x",
        "  more text",
        "",
        "  1: Understood   0: Dismiss",
    ]);
    assert_eq!(
        labels_of(&rows),
        [(1, "Understood".to_owned()), (0, "Dismiss".to_owned())]
    );
    assert_eq!(
        read(&rows).prompt.expect("a prompt").subject,
        "Heads up · A note 1: x more text"
    );
}

#[test]
fn an_indented_notice_is_not_a_heads_up() {
    let quoted = over_box(&[
        "  ✦ Heads up · A quoted note",
        "  1: Understood   0: Dismiss",
    ]);
    assert_eq!(read(&quoted).prompt, None);
    let dismissed = over_box(&["  ✦ Dismissed.   1: That was helpful   0: Dismiss"]);
    assert_eq!(read(&dismissed).prompt, None);
}

#[test]
fn a_you_should_know_tag_reads_as_a_heads_up() {
    let rows = over_box(&[
        "✦ You should know · A note says the drive gets wiped.",
        "  1: Learn more   2: Knew this already   0: Dismiss",
    ]);
    let prompt = read(&rows).prompt.expect("a prompt");
    assert_eq!(prompt.kind, ChatPromptKind::HeadsUp);
    assert_eq!(
        prompt.subject,
        "You should know · A note says the drive gets wiped."
    );
}

#[test]
fn a_quoted_notice_above_a_dismissed_step_reads_the_step() {
    let rows = over_box(&[
        "✦ Heads up · quoted text",
        "",
        "✦ Dismissed.   1: That was helpful   2: Not relevant",
        "  0: Dismiss",
    ]);
    let prompt = read(&rows).prompt.expect("the dismissed step is a prompt");
    assert_eq!(prompt.subject, "Dismissed.");
    assert_eq!(
        labels_of(&rows),
        [
            (1, "That was helpful".to_owned()),
            (2, "Not relevant".to_owned()),
            (0, "Dismiss".to_owned())
        ]
    );
}

#[test]
fn a_heads_up_row_with_no_clip_row_reads_as_today() {
    let rows = over_box(&[
        "                                                           [-]",
        "✦ Heads up · A note says the drive gets wiped.",
        "  1: Understood   0: Dismiss",
    ]);
    let prompt = read(&rows).prompt.expect("today's key-row path reads it");
    assert_eq!(prompt.kind, ChatPromptKind::HeadsUp);
    assert_eq!(
        prompt.subject,
        "Heads up · A note says the drive gets wiped."
    );
    assert_eq!(
        labels_of(&rows),
        [(1, "Understood".to_owned()), (0, "Dismiss".to_owned())]
    );
}

#[test]
fn a_heads_up_clipped_band_key_row_ending_in_the_hide_toggle_reads_its_pairs() {
    let rows = over_box(&[
        "  1: Learn more   2: Knew this already   0: Dismiss  [-]",
        "↓ 3 more",
    ]);
    let prompt = read(&rows).prompt.expect("the clipped band reads");
    assert_eq!(prompt.kind, ChatPromptKind::HeadsUp);
    assert_eq!(prompt.subject, "");
    assert_eq!(prompt.body, "");
    assert_eq!(
        labels_of(&rows),
        [
            (1, "Learn more".to_owned()),
            (2, "Knew this already".to_owned()),
            (0, "Dismiss".to_owned())
        ]
    );
}

#[test]
fn a_heads_up_clipped_band_reads_a_clip_row_counting_both_sides() {
    let rows = over_box(&[
        "  - Step 11: the nightly job copies the note  [-]",
        "    note 11 to the shared drive.",
        "↑ 3 more · ↓ 2 more",
    ]);
    let prompt = read(&rows)
        .prompt
        .expect("the clip row counting both sides reads");
    assert_eq!(prompt.kind, ChatPromptKind::HeadsUp);
    assert_eq!(prompt.subject, "");
    assert_eq!(labels_of(&rows), []);
}

#[test]
fn a_quoted_heads_up_title_inside_a_clipped_band_does_not_anchor_it() {
    let rows = over_box(&[
        "  a reply quoting the notice  [-]",
        "  ✦ Heads up · a quoted title",
        "  more quoted text",
        "↓ 3 more",
    ]);
    let prompt = read(&rows).prompt.expect("the clipped band reads");
    assert_eq!(prompt.subject, "");
}

#[test]
fn a_heads_up_title_row_carrying_the_hide_toggle_drops_it() {
    let rows = over_box(&[
        "✦ Heads up · The nightly sync job you set up earlier     [-]",
        "  copies every note in this folder, including the",
        "↑ 1 more · ↓ 2 more",
    ]);
    let prompt = read(&rows).prompt.expect("the clipped band reads");
    assert_eq!(
        prompt.subject,
        "Heads up · The nightly sync job you set up earlier copies every note in this folder, \
             including the"
    );
    assert_eq!(labels_of(&rows), []);
}

#[test]
fn a_cut_off_offer_stays_no_prompt() {
    let rows = over_box(&[
        "✦ Heads up · A note says the drive gets wiped and more text follows on this row",
        "  and on this row too",
        "↓ 1 more",
    ]);
    assert!(read(&rows).prompt.is_none());
}

#[test]
fn the_try_placeholder_reads_ready() {
    let screen = read(&boxed(
        &["✻ Baked for 22s"],
        &["❯ Try \"fix typecheck errors\""],
    ));
    assert_eq!(
        screen,
        ChatScreen {
            composer: ComposerState::Ready,
            prompt: None,
        }
    );
    let working = read(&boxed(&["· Cooking… (21s · ↓ 1.1k tokens)"], &["❯"]));
    assert_eq!(working.composer, ComposerState::Working);
    let typed = read(&boxed(&[], &["❯ fix the tests"]));
    assert_eq!(typed.composer, ComposerState::Draft);
}
