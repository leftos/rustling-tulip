//! Finding the panel drawn right of the conversation and cutting the rows to
//! what stands left of it.

use super::PANEL_EDGE;
use super::rows::{cells, char_at_cell};

/// Each row's length in characters left of a right-hand side panel's edge,
/// when one is drawn: every non-empty row, at least two of them, draws
/// [`PANEL_EDGE`] in one cell column past the first. `None` when no panel is
/// drawn.
fn side_panel_ends(rows: &[String]) -> Option<Vec<usize>> {
    let mut drawn = rows.iter().filter(|row| !row.trim().is_empty());
    let first = drawn.next()?;
    drawn.next()?;
    let column = first
        .chars()
        .scan(0, |cell, c| {
            let at = *cell;
            *cell += cells(c);
            Some((at, c))
        })
        .filter(|&(at, c)| at > 0 && c == PANEL_EDGE)
        .map(|(at, _)| at)
        .find(|&column| {
            rows.iter()
                .filter(|row| !row.trim().is_empty())
                .all(|row| char_at_cell(row, column).is_some_and(|(_, c)| c == PANEL_EDGE))
        })?;
    Some(
        rows.iter()
            .map(|row| char_at_cell(row, column).map_or(usize::MAX, |(index, _)| index))
            .collect(),
    )
}

/// `rows`, each cut to the length `ends` gives it (a row past `ends` whole),
/// trailing spaces trimmed.
pub(super) fn cut_rows(rows: &[String], ends: &[usize]) -> Vec<String> {
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            let end = ends.get(index).copied().unwrap_or(usize::MAX);
            let left: String = row.chars().take(end).collect();
            left.trim_end().to_owned()
        })
        .collect()
}

/// `rows` with a right-hand side panel cut off, when one is drawn; `None`
/// when none is.
pub(super) fn left_of_side_panel(rows: &[String]) -> Option<Vec<String>> {
    side_panel_ends(rows).map(|ends| cut_rows(rows, &ends))
}

/// `rows` and `dim` with a right-hand side panel cut off both, at the
/// column `rows` draws its edge in (`dim` lines up with `rows` character for
/// character); `None` when no panel is drawn.
pub(super) fn without_side_panel(
    rows: &[String],
    dim: &[String],
) -> Option<(Vec<String>, Vec<String>)> {
    let ends = side_panel_ends(rows)?;
    Some((cut_rows(rows, &ends), cut_rows(dim, &ends)))
}

/// `rows` and `dim`, or the copies `cut` holds with a side panel cut off.
pub(super) fn panel_cut<'a>(
    rows: &'a [String],
    dim: &'a [String],
    cut: Option<&'a (Vec<String>, Vec<String>)>,
) -> (&'a [String], &'a [String]) {
    cut.map_or((rows, dim), |(rows, dim)| (rows.as_slice(), dim.as_slice()))
}
