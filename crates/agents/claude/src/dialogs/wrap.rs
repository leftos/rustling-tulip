//! Joins rows the terminal wrapped, keeping a path or an address split across
//! two rows whole.

/// Append `text`, the row under the drawn row `upper`, to `target`: right
/// after it when `upper` ends a path or web address hard-wrapped at the
/// dialog's `width` ([`wraps_mid_token`]), else after one space; with no
/// space in front of the first text.
pub(super) fn push_row(target: &mut String, upper: &str, text: &str, width: usize) {
    if !target.is_empty() && !wraps_mid_token(upper, text, width) {
        target.push(' ');
    }
    target.push_str(text);
}

/// Whether the drawn row `upper` and the `next` row's text are one path or
/// web address split where the dialog `width` columns wide ran out: `upper`
/// fills the width (within one cell), its last token and `next`'s first word
/// are the two pieces of one ([`split_a_token`]), `next` does not open a list
/// item, and that token with `next`'s first word is longer than the row's
/// text (the width less the row's indent and `│` gutter, within one cell):
/// the agent's wrap splits a word only when it outgrows a whole row, and
/// moves a shorter one whole.
fn wraps_mid_token(upper: &str, next: &str, width: usize) -> bool {
    let upper = upper.trim_end();
    let drawn = upper.chars().count();
    if drawn + 1 < width || opens_a_list(next) {
        return false;
    }
    let (Some(last), Some(first)) = (
        upper.split_whitespace().last(),
        next.split_whitespace().next(),
    ) else {
        return false;
    };
    if !split_a_token(last, first) {
        return false;
    }
    let text = upper.trim_start();
    let text = text.strip_prefix('│').map_or(text, str::trim_start);
    let indent = drawn - text.chars().count();
    last.chars().count() + first.chars().count() + 1 > width.saturating_sub(indent)
}

/// Whether `last`, the drawn row's last token, and `first`, the next row's
/// first word, are one path or web address split across the rows: `last` is
/// one ([`is_path_token`]) or ends a web address's `:/`; else `last` holds a
/// single `/`, `first` carries one too, and `first` does not open a path or
/// address of its own.
fn split_a_token(last: &str, first: &str) -> bool {
    if is_path_token(last) || last.ends_with(":/") {
        return true;
    }
    last.matches('/').count() == 1 && first.contains('/') && !opens_a_path(first)
}

/// Whether `token` reads as a path or web address: after a leading quote or
/// bracket goes, a drive (`C:`) at its start, a `\`, a `://`, a leading `/`,
/// `./`, `../` or `~/`, or two `/`, and it does not end in `.`, `,` or `)`,
/// which end a sentence or an aside instead. A single `/` between two words
/// ("and/or") is prose.
pub(super) fn is_path_token(token: &str) -> bool {
    if token.ends_with(['.', ',', ')']) {
        return false;
    }
    let bare = token.trim_start_matches(['\'', '"', '`', '(', '[', '<']);
    has_drive(bare)
        || token.contains('\\')
        || token.contains("://")
        || opens_with_a_slash(bare)
        || token.matches('/').count() >= 2
}

/// Whether `token` opens a path or web address: a drive (`C:`) at its start,
/// a `://`, or a leading `/`, `./`, `../` or `~/`.
fn opens_a_path(token: &str) -> bool {
    let bare = token.trim_start_matches(['\'', '"', '`', '(', '[', '<']);
    has_drive(bare) || token.contains("://") || opens_with_a_slash(bare)
}

/// Whether `bare` starts with a drive (`C:`), alone or before a separator.
fn has_drive(bare: &str) -> bool {
    let mut chars = bare.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.next() == Some(':')
        && chars.next().is_none_or(|c| matches!(c, '\\' | '/'))
}

/// Whether `bare` opens with `/`, `./`, `../` or `~/`.
fn opens_with_a_slash(bare: &str) -> bool {
    ["/", "./", "../", "~/"]
        .iter()
        .any(|prefix| bare.starts_with(prefix))
}

/// Whether `text` opens with a bullet (`-`, `*`, `•`, `·`) or a number
/// (`1.`, `2)`), so it starts an item rather than continuing a token.
fn opens_a_list(text: &str) -> bool {
    let Some(first) = text.split_whitespace().next() else {
        return false;
    };
    if matches!(first, "-" | "*" | "•" | "·") {
        return true;
    }
    first
        .strip_suffix(['.', ')'])
        .is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
}
