//! Where a diff's rows sit once its long lines wrap. A model row (one old line
//! beside one new line) takes as many visual rows as its longer side has
//! segments; with no line broken, a visual row is a model row. The layout only
//! maps between the two and to the bytes a segment shows: the model stays the
//! one list of rows, and the caller decides where a line breaks.

use std::collections::HashMap;
use std::ops::Range;

use crate::diff_view::Half;

/// One drawn row: a model row and which of its segments, from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VisualRow {
    pub(crate) row: usize,
    pub(crate) segment: usize,
}

/// A place in the diff that survives a new layout: a byte of one side's line
/// in a model row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Anchor {
    pub(crate) row: usize,
    pub(crate) half: Half,
    pub(crate) byte: usize,
}

impl Anchor {
    /// The start of model row `row`.
    pub(crate) fn row(row: usize) -> Self {
        Self {
            row,
            half: Half::New,
            byte: 0,
        }
    }
}

/// The visual rows of a diff's model rows, and the bytes each shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WrapLayout {
    rows: usize,
    /// Each model row's first visual row, then the count of visual rows;
    /// empty when no line breaks, where the two indexes are the same.
    first: Vec<usize>,
    /// The bytes the second and later segments start at, for the lines that
    /// break, by model row.
    old: HashMap<usize, Vec<usize>>,
    new: HashMap<usize, Vec<usize>>,
}

impl WrapLayout {
    /// `rows` model rows of one visual row each.
    pub(crate) fn identity(rows: usize) -> Self {
        Self {
            rows,
            first: Vec::new(),
            old: HashMap::new(),
            new: HashMap::new(),
        }
    }

    /// `rows` model rows whose lines break where `breaks` says: the
    /// ascending bytes the second and later segments of a side start at, none
    /// for a line that fits or a missing side.
    pub(crate) fn wrapped(rows: usize, mut breaks: impl FnMut(usize, Half) -> Vec<usize>) -> Self {
        let mut layout = Self::identity(rows);
        let mut first = Vec::with_capacity(rows + 1);
        let mut next = 0;
        for row in 0..rows {
            first.push(next);
            let (old, new) = (breaks(row, Half::Old), breaks(row, Half::New));
            next += old.len().max(new.len()) + 1;
            if !old.is_empty() {
                layout.old.insert(row, old);
            }
            if !new.is_empty() {
                layout.new.insert(row, new);
            }
        }
        first.push(next);
        if next > rows {
            layout.first = first;
        }
        layout
    }

    /// How many visual rows there are.
    pub(crate) fn visual_rows(&self) -> usize {
        self.first.last().copied().unwrap_or(self.rows)
    }

    /// The first visual row of model row `row`; the count of visual rows past
    /// the last one.
    fn first_visual(&self, row: usize) -> usize {
        if self.first.is_empty() {
            row.min(self.rows)
        } else {
            self.first
                .get(row)
                .copied()
                .unwrap_or_else(|| self.visual_rows())
        }
    }

    /// The visual rows the model rows `rows` take.
    pub(crate) fn visual_range(&self, rows: &Range<usize>) -> Range<usize> {
        self.first_visual(rows.start)..self.first_visual(rows.end)
    }

    /// The model row and segment visual row `visual` shows; `None` past the
    /// last one.
    pub(crate) fn locate(&self, visual: usize) -> Option<VisualRow> {
        if visual >= self.visual_rows() {
            return None;
        }
        let row = if self.first.is_empty() {
            visual
        } else {
            self.first
                .partition_point(|first| *first <= visual)
                .checked_sub(1)?
        };
        Some(VisualRow {
            row,
            segment: visual - self.first_visual(row),
        })
    }

    /// Where `half`'s line of model row `row` breaks.
    fn breaks(&self, row: usize, half: Half) -> &[usize] {
        let lines = match half {
            Half::Old => &self.old,
            Half::New => &self.new,
        };
        lines.get(&row).map_or(&[], Vec::as_slice)
    }

    /// The bytes of `half`'s line, `len` bytes long, that `at` shows;
    /// `None` when the line has fewer segments.
    pub(crate) fn segment(&self, at: VisualRow, half: Half, len: usize) -> Option<Range<usize>> {
        let breaks = self.breaks(at.row, half);
        let start = match at.segment.checked_sub(1) {
            None => 0,
            Some(before) => *breaks.get(before)?,
        };
        Some(start..breaks.get(at.segment).copied().unwrap_or(len))
    }

    /// The start of visual row `visual`, clamped to the last one: on the new
    /// side, or on the old one where only it has that segment.
    pub(crate) fn anchor_at(&self, visual: usize) -> Anchor {
        let last = self.visual_rows().saturating_sub(1);
        let Some(at) = self.locate(visual.min(last)) else {
            return Anchor::row(0);
        };
        let start = |half| {
            let before = at.segment.checked_sub(1)?;
            let byte = *self.breaks(at.row, half).get(before)?;
            Some(Anchor {
                row: at.row,
                half,
                byte,
            })
        };
        start(Half::New)
            .or_else(|| start(Half::Old))
            .unwrap_or_else(|| Anchor::row(at.row))
    }

    /// The visual row whose segment holds `anchor`'s byte.
    pub(crate) fn visual_of(&self, anchor: Anchor) -> usize {
        let segment = self
            .breaks(anchor.row, anchor.half)
            .partition_point(|start| *start <= anchor.byte);
        self.first_visual(anchor.row) + segment
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A layout of rows given as (old, new) lines, each broken after every
    /// `width` characters; a `None` side is a filler.
    fn layout(rows: &[(Option<&str>, Option<&str>)], width: usize) -> WrapLayout {
        WrapLayout::wrapped(rows.len(), |row, half| {
            let line = match half {
                Half::Old => rows[row].0,
                Half::New => rows[row].1,
            };
            line.unwrap_or_default()
                .char_indices()
                .step_by(width)
                .skip(1)
                .map(|(at, _)| at)
                .collect()
        })
    }

    fn at(row: usize, segment: usize) -> VisualRow {
        VisualRow { row, segment }
    }

    /// The (row, segment) of every visual row.
    fn placed(layout: &WrapLayout) -> Vec<(usize, usize)> {
        (0..layout.visual_rows())
            .filter_map(|visual| layout.locate(visual))
            .map(|at| (at.row, at.segment))
            .collect()
    }

    #[test]
    fn an_empty_model_has_no_rows() {
        let empty = layout(&[], 4);
        assert_eq!(empty.visual_rows(), 0);
        assert_eq!(empty.locate(0), None);
        assert_eq!(empty.visual_range(&(0..0)), 0..0);
        assert_eq!(empty.anchor_at(3), Anchor::row(0));
        assert_eq!(empty.visual_of(Anchor::row(0)), 0);
    }

    #[test]
    fn with_no_line_broken_a_visual_row_is_a_model_row() {
        let short = layout(&[(Some("a"), Some("b")), (Some("c"), None)], 4);
        assert_eq!(short, WrapLayout::identity(2));
        assert_eq!(placed(&short), [(0, 0), (1, 0)]);
        assert_eq!(short.locate(2), None);
        assert_eq!(short.visual_range(&(1..2)), 1..2);
        assert_eq!(short.segment(at(1, 0), Half::Old, 1), Some(0..1));
        assert_eq!(short.anchor_at(1), Anchor::row(1));
        assert_eq!(short.visual_of(Anchor::row(1)), 1);
    }

    #[test]
    fn a_longer_old_side_sets_the_rows_height() {
        let layout = layout(
            &[
                (Some("a"), Some("a")),
                (Some("abcdefghij"), Some("abcde")),
                (Some("z"), Some("z")),
            ],
            4,
        );
        assert_eq!(placed(&layout), [(0, 0), (1, 0), (1, 1), (1, 2), (2, 0)]);
        assert_eq!(layout.visual_range(&(1..2)), 1..4);
        assert_eq!(layout.visual_range(&(1..3)), 1..5);
        assert_eq!(layout.segment(at(1, 0), Half::Old, 10), Some(0..4));
        assert_eq!(layout.segment(at(1, 2), Half::Old, 10), Some(8..10));
        assert_eq!(layout.segment(at(1, 1), Half::New, 5), Some(4..5));
        assert_eq!(layout.segment(at(1, 2), Half::New, 5), None, "a pad");
    }

    #[test]
    fn a_longer_new_side_sets_the_rows_height() {
        let layout = layout(
            &[(Some("ab"), Some("abcdefghi")), (Some("z"), Some("z"))],
            4,
        );
        assert_eq!(placed(&layout), [(0, 0), (0, 1), (0, 2), (1, 0)]);
        assert_eq!(layout.segment(at(0, 0), Half::Old, 2), Some(0..2));
        assert_eq!(layout.segment(at(0, 1), Half::Old, 2), None);
        assert_eq!(layout.segment(at(0, 2), Half::New, 9), Some(8..9));
    }

    #[test]
    fn a_filler_side_takes_its_rows_height_from_the_other() {
        let layout = layout(&[(None, Some("abcdef")), (Some("abcdef"), None)], 4);
        assert_eq!(placed(&layout), [(0, 0), (0, 1), (1, 0), (1, 1)]);
        assert_eq!(layout.segment(at(0, 1), Half::Old, 0), None);
        assert_eq!(
            layout.anchor_at(3),
            Anchor {
                row: 1,
                half: Half::Old,
                byte: 4
            },
            "only the old side has that segment"
        );
        assert_eq!(layout.visual_of(layout.anchor_at(3)), 3);
    }

    #[test]
    fn a_very_long_line_keeps_every_byte_once() {
        let line = "x".repeat(10_000);
        let layout = layout(&[(Some(&line), Some(&line))], 60);
        assert_eq!(layout.visual_rows(), 167);
        let mut end = 0;
        for visual in 0..layout.visual_rows() {
            let shown = layout
                .locate(visual)
                .and_then(|at| layout.segment(at, Half::New, line.len()));
            let Some(shown) = shown else {
                unreachable!("visual row {visual} shows a segment");
            };
            assert_eq!(shown.start, end, "visual row {visual}");
            end = shown.end;
        }
        assert_eq!(end, line.len());
    }

    #[test]
    fn an_anchor_finds_the_segment_holding_its_byte() {
        let layout = layout(&[(None, Some("ab")), (None, Some("abcdefghij"))], 4);
        let visual = |byte| {
            layout.visual_of(Anchor {
                row: 1,
                half: Half::New,
                byte,
            })
        };
        assert_eq!(visual(0), 1);
        assert_eq!(visual(3), 1, "a segment's last byte");
        assert_eq!(visual(4), 2, "the next one's first byte");
        assert_eq!(visual(7), 2);
        assert_eq!(visual(8), 3);
        assert_eq!(visual(9), 3, "the line's last byte");
        for row in 0..layout.visual_rows() {
            assert_eq!(layout.visual_of(layout.anchor_at(row)), row);
        }
    }

    #[test]
    fn a_break_beside_a_multi_byte_character_stays_on_its_boundary() {
        let line = "aé日本😀z";
        let layout = layout(&[(None, Some(line))], 3);
        let shown: Vec<&str> = (0..layout.visual_rows())
            .filter_map(|visual| layout.segment(layout.locate(visual)?, Half::New, line.len()))
            .filter_map(|bytes| line.get(bytes))
            .collect();
        assert_eq!(shown, ["aé日", "本😀z"]);
        let inside = Anchor {
            row: 0,
            half: Half::New,
            byte: "aé日".len(),
        };
        assert_eq!(layout.visual_of(inside), 1);
    }
}
