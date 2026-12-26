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
    read(rows).prompt.map_or_default(|prompt| {
        prompt
            .options
            .iter()
            .map(|option| (option.number, option.label.clone()))
            .collect()
    })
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

/// The row a notice's band starts on over a 60-column box.
const TOGGLE_ROW: &str = "                                                        [-]";

/// A collapsed offer as drawn with no `✦`.
const INDENTED_OFFER: [&str; 3] = [
    "  Heads up · A note says the drive gets",
    "  wiped nightly.",
    "  1: Learn more   2: Knew this already   0: Dismiss",
];

/// `top` over the indented offer and `under`, over the input box.
fn indented_offer(top: &[&str], under: &[&str]) -> Vec<String> {
    over_box(&[top, INDENTED_OFFER.as_slice(), under].concat())
}

/// The options of the collapsed offer.
fn offer_labels() -> Vec<(u32, String)> {
    [(1, "Learn more"), (2, "Knew this already"), (0, "Dismiss")]
        .map(|(number, label)| (number, label.to_owned()))
        .to_vec()
}

#[test]
fn an_indented_offer_under_the_hide_toggle_reads() {
    let rows = indented_offer(&[TOGGLE_ROW], &[""]);
    let prompt = read(&rows).prompt.expect("the indented offer reads");
    assert_eq!(prompt.kind, ChatPromptKind::HeadsUp);
    assert_eq!(
        prompt.subject,
        "Heads up · A note says the drive gets wiped nightly."
    );
    assert_eq!(labels_of(&rows), offer_labels());
}

#[test]
fn an_indented_offer_needs_the_hide_toggle_at_the_box_edge() {
    assert_eq!(read(&indented_offer(&[], &[""])).prompt, None);
    let short = TOGGLE_ROW.strip_prefix(' ').expect("a padded toggle row");
    assert_eq!(read(&indented_offer(&[short], &[""])).prompt, None);
}

#[test]
fn a_transcript_row_under_an_indented_offer_makes_it_transcript() {
    for under in ["✻ Cooked for 0s · done 10:21 PM", "  ⎿  tool output"] {
        let rows = indented_offer(&[TOGGLE_ROW], &["", under]);
        assert_eq!(read(&rows).prompt, None, "{under}");
    }
}

#[test]
fn the_lower_band_wins_over_a_quoted_one() {
    let quoted = [
        TOGGLE_ROW,
        "  Heads up · A quoted note.",
        "  1: Understood   0: Dismiss",
        "● A reply row.",
        TOGGLE_ROW,
    ];
    let rows = indented_offer(&quoted, &[""]);
    let prompt = read(&rows).prompt.expect("the lower band reads");
    assert_eq!(
        prompt.subject,
        "Heads up · A note says the drive gets wiped nightly."
    );
    assert_eq!(labels_of(&rows), offer_labels());
}

#[test]
fn an_indented_dismissed_row_with_no_keys_is_no_prompt() {
    let rows = over_box(&[TOGGLE_ROW, "  Dismissed.", ""]);
    assert_eq!(read(&rows).prompt, None);
}

#[test]
fn a_clipped_band_under_the_effort_row_reads_its_indented_title() {
    let rows = over_box(&[
        TOGGLE_ROW,
        "  Heads up · A note says the drive gets",
        "  wiped nightly.",
        "",
        "↓ 29 more",
        "                                       ◐ medium · /effort",
    ]);
    let prompt = read(&rows).prompt.expect("the clipped band reads");
    assert_eq!(
        prompt.subject,
        "Heads up · A note says the drive gets wiped nightly."
    );
    assert_eq!(labels_of(&rows), []);
}

#[test]
fn a_toggle_row_with_wide_characters_aligns_by_cells() {
    let toggle = format!("漢漢{}[-]", " ".repeat(52));
    let rows = indented_offer(&[toggle.as_str()], &[""]);
    assert_eq!(labels_of(&rows), offer_labels());
}

#[test]
fn the_rows_under_a_band_block_it_only_when_the_transcript_drew_them() {
    let kept = [
        "  text",
        "",
        "↓ 29 more",
        "                 ● high · /effort",
        "                                       ◐ medium · /effort",
        "                                ctrl+g to edit in Notepad",
        "[build] 12 of 40 done",
        "▶ Build 12 of 40",
        "Build 12 of 40 done",
    ];
    for under in kept {
        let rows = indented_offer(&[TOGGLE_ROW], &["", under]);
        assert_eq!(labels_of(&rows), offer_labels(), "{under}");
    }
    let blocking = [
        "● reply",
        "  ⎿  output",
        "❯ prompt",
        "· Cooking… (2s)",
        "* Percolating…",
        "✻ Cooked for 0s · done 10:21 PM",
        "✽ Settings form… (5s)",
    ];
    for under in blocking {
        let rows = indented_offer(&[TOGGLE_ROW], &["", under]);
        assert_eq!(read(&rows).prompt, None, "{under}");
    }
}

#[test]
fn a_dismissed_row_carrying_the_hide_toggle_reads_the_keys_under_it() {
    let dismissed = format!("  Dismissed.{}[-]", " ".repeat(44));
    let rows = over_box(&[dismissed.as_str(), "  1: That was helpful", "  0: Dismiss"]);
    assert_eq!(
        labels_of(&rows),
        [
            (1, "That was helpful".to_owned()),
            (0, "Dismiss".to_owned())
        ]
    );
}

/// The rows of `band` over a box holding a draft whose rows look like keys.
fn over_keyed_draft(band: &[&str]) -> Vec<String> {
    let mut rows = over_box(band);
    let body = rows.len() - 3;
    rows.splice(
        body..=body,
        ["❯ notes", "  1: build", "  2: test"].map(str::to_owned),
    );
    rows
}

#[test]
fn a_clipped_notice_never_takes_its_keys_from_the_draft() {
    for (top, title) in [
        (TOGGLE_ROW, "  Heads up · A note says the drive gets wiped."),
        (TOGGLE_ROW, "✦ Heads up · A note says the drive gets wiped."),
    ] {
        let rows = over_keyed_draft(&[top, title, "", "↓ 29 more"]);
        let prompt = read(&rows).prompt.expect("the clipped band reads");
        assert_eq!(
            prompt.subject, "Heads up · A note says the drive gets wiped.",
            "{title}"
        );
        assert_eq!(labels_of(&rows), [], "{title}");
    }
}

#[test]
fn an_offer_under_the_high_effort_row_reads_its_card() {
    let rows = indented_offer(&[TOGGLE_ROW], &["                 ● high · /effort"]);
    assert_eq!(labels_of(&rows), offer_labels());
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
