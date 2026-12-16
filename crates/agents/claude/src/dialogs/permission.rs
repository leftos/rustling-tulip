//! Reads permission and plan-approval dialogs.

use protocol::{ChatPrompt, ChatPromptKind};

use super::Parsed;
use super::rows::{
    collect_options, find, footer_text, hint_contains, hint_is, indent_of, is_box_rule, prompt,
    text_block,
};

/// The label start of a permission option that saves an allow rule; the
/// rule follows it.
const ALWAYS_ALLOW: [&str; 2] = [
    "Yes, and don\u{2019}t ask again for: ",
    "Yes, and don't ask again for: ",
];

/// A permission dialog: the kind row under the dialog's rule, the subject,
/// the content, the `Do you want to …?` question and its numbered options,
/// then the footer [`is_permission_footer`] reads.
pub(super) fn parse_permission(rows: &[String], start: usize) -> Option<Parsed> {
    let question = find(rows, start, |row| {
        row.trim_start().starts_with("Do you want to")
    })?;
    let Some((footer, footer_hints)) = (question + 1..rows.len())
        .find_map(|index| permission_footer(rows, index).map(|text| (index, text)))
    else {
        return Some(Parsed::HalfDrawn);
    };
    let options = collect_options(&rows[question + 1..footer], |_| false);
    if options.is_empty() {
        return Some(Parsed::HalfDrawn);
    }
    let head = &rows[start..question];
    let kind_row = head.iter().position(|row| !row.trim().is_empty());
    let indent = kind_row.map_or(0, |index| indent_of(&head[index]));
    let after_kind = kind_row.map_or(head.len(), |index| index + 1);
    let subject_row = (after_kind..head.len()).find(|&index| {
        let text = head[index].trim();
        !text.is_empty() && !text.starts_with("Tip:")
    });
    let subject = subject_row.map_or_else(String::new, |index| head[index].trim().to_owned());
    let content_from = subject_row.map_or(after_kind, |index| index + 1);
    let content: Vec<&str> = head[content_from..]
        .iter()
        .map(String::as_str)
        .filter(|row| is_permission_content(row))
        .collect();
    let always_allow_tip = options.iter().find_map(|option| {
        ALWAYS_ALLOW
            .iter()
            .find_map(|prefix| option.label.strip_prefix(prefix))
            .map(str::to_owned)
    });
    Some(Parsed::prompt(ChatPrompt {
        can_amend: hint_contains(&footer_hints, AMEND_HINT),
        always_allow_tip,
        ..prompt(
            ChatPromptKind::Permission,
            subject,
            text_block(&content, indent),
            options,
        )
    }))
}

/// The permission footer's hint that Tab opens the command for amending.
const AMEND_HINT: &str = "Tab to amend";

/// The hints a permission footer may carry beside its `Esc to cancel`.
const PERMISSION_FOOTER_HINTS: [&str; 3] = [
    AMEND_HINT,
    "ctrl+e to explain",
    "ctrl+x r to report unwanted prompt",
];

/// The text of the permission footer starting on `rows[index]`, when one
/// starts there: the row itself when [`is_permission_footer`] accepts it,
/// else the row joined with the rows a narrow pane wraps the footer onto
/// ([`footer_text`]) when it accepts that.
fn permission_footer(rows: &[String], index: usize) -> Option<String> {
    let row = rows[index].as_str();
    if is_permission_footer(row) {
        return Some(row.to_owned());
    }
    let joined = footer_text(rows, index);
    is_permission_footer(&joined).then_some(joined)
}

/// Whether `row` is a permission dialog's footer: its hints, parted by
/// `·`, name `Esc to cancel` and otherwise only [`PERMISSION_FOOTER_HINTS`],
/// in any order and any case. Older versions draw ` Esc to cancel · Tab to
/// amend` (Tab and Down take the amend hint off), some with ` · ctrl+e to
/// explain` after it; 2.1.346 draws ` tab to amend · ctrl+x r to report
/// unwanted prompt · esc to cancel`.
fn is_permission_footer(row: &str) -> bool {
    let mut cancels = false;
    for hint in row.split('·').map(str::trim) {
        if hint_is(hint, "Esc to cancel") {
            cancels = true;
        } else if !PERMISSION_FOOTER_HINTS
            .iter()
            .any(|known| hint_is(hint, known))
        {
            return false;
        }
    }
    cancels
}

/// Whether a row between a permission dialog's subject and its question is
/// part of what the tool would do, rather than a box rule, an advert or the
/// approval notice.
fn is_permission_content(row: &str) -> bool {
    let text = row.trim();
    !(is_box_rule(row) || text.starts_with("Tip:") || text == "This command requires approval")
}

/// A plan approval: the plan's box, the `Would you like to proceed?` row,
/// the options under it, then the `ctrl+g to edit in Notepad` footer.
pub(super) fn parse_plan(rows: &[String], start: usize) -> Option<Parsed> {
    let proceed = find(rows, start, |row| {
        row.contains("Would you like to proceed?")
    });
    let ready = find(rows, start, |row| row.trim() == "Ready to code?");
    if proceed.is_none() && ready.is_none() {
        return None;
    }
    let Some(proceed) = proceed else {
        return Some(Parsed::HalfDrawn);
    };
    let Some(footer) = find(rows, proceed + 1, |row| {
        row.contains("ctrl+g to edit in Notepad")
    }) else {
        return Some(Parsed::HalfDrawn);
    };
    let options = collect_options(&rows[proceed + 1..footer], |row| {
        row.trim_start().starts_with("shift+tab to approve")
    });
    if options.is_empty() {
        return Some(Parsed::HalfDrawn);
    }
    let plan = plan_rows(&rows[..proceed]);
    let indent = plan
        .iter()
        .filter(|row| !row.trim().is_empty())
        .map(|row| indent_of(row))
        .min()
        .unwrap_or(0);
    let subject = plan
        .iter()
        .map(|row| row.trim())
        .find(|text| !text.is_empty())
        .unwrap_or_default()
        .to_owned();
    Some(Parsed::prompt(prompt(
        ChatPromptKind::Plan,
        subject,
        text_block(&plan, indent),
        options,
    )))
}

/// The rows inside the plan's `╌` box, above `rows`' end. A box whose top
/// rule scrolled off starts at the top of the screen, or under the
/// `Here is Claude's plan:` row when that is still drawn.
fn plan_rows(rows: &[String]) -> Vec<&str> {
    let from = rows
        .iter()
        .rposition(|row| row.trim() == "Here is Claude's plan:")
        .map_or(0, |index| index + 1);
    let rules: Vec<usize> = (from..rows.len())
        .filter(|&index| is_box_rule(&rows[index]))
        .collect();
    let (open, close) = match rules[..] {
        [] => return Vec::new(),
        [close] => (from, close),
        [open, .., close] => (open + 1, close),
    };
    rows[open..close].iter().map(String::as_str).collect()
}
