//! When a viewer tab's header is too narrow to hold the file name whole
//! beside all its buttons: the less-used actions (Open in default app,
//! Reveal, Copy path, Copy all) then fold into the header's ⋯ menu, all of
//! them together, while Rendered / Source stays in the bar.

use crate::path_box::{PATH_FOLDER_MIN, PATH_GAP};

/// The header row's left padding, as `viewer_header` draws it.
pub(crate) const PAD_LEFT: f32 = 14.0;

/// The header row's right padding, as `viewer_header` draws it.
pub(crate) const PAD_RIGHT: f32 = 10.0;

/// The gap between two items of the header row.
pub(crate) const GAP: f32 = 8.0;

/// What a viewer header has to fit in one row, in pixels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ViewerHeaderFit {
    /// The header's whole width.
    pub(crate) width: f32,
    /// The header's text size, which the folder's least width is in ems of.
    pub(crate) text: f32,
    /// The file name's width, whole.
    pub(crate) name: f32,
    /// The Rendered / Source toggle's width; 0 for a tab that draws none.
    pub(crate) toggle: f32,
    /// Each action button's width, in header order.
    pub(crate) actions: Vec<f32>,
}

impl ViewerHeaderFit {
    /// The width the row needs to show everything inline: padding, the
    /// file name whole with its folder at its least width, the toggle when
    /// there is one and each action, a [`GAP`] before each item after the
    /// path.
    pub(crate) fn inline_width(&self) -> f32 {
        let path = self.name + PATH_GAP + self.text * PATH_FOLDER_MIN;
        let toggle = if self.toggle > 0.0 {
            GAP + self.toggle
        } else {
            0.0
        };
        let actions: f32 = self.actions.iter().map(|action| GAP + action).sum();
        PAD_LEFT + path + toggle + actions + PAD_RIGHT
    }

    /// Whether the actions fold into the ⋯ menu: the row cannot hold them
    /// inline beside the whole file name.
    pub(crate) fn folds(&self) -> bool {
        self.inline_width() > self.width
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Markdown tab at 12 px text: a 60 px name, the 130 px toggle and
    /// the four actions.
    fn markdown(width: f32) -> ViewerHeaderFit {
        ViewerHeaderFit {
            width,
            text: 12.0,
            name: 60.0,
            toggle: 130.0,
            actions: vec![130.0, 60.0, 75.0, 65.0],
        }
    }

    /// Padding 14 and 10, the name, the 6 px path gap, the 30 px folder,
    /// the toggle and the four actions summing 330, five gaps.
    const MARKDOWN_NEED: f32 = 14.0 + 60.0 + 6.0 + 30.0 + 130.0 + 330.0 + 5.0 * GAP + 10.0;

    #[test]
    fn the_threshold_counts_every_item_and_gap() {
        assert!((markdown(0.0).inline_width() - MARKDOWN_NEED).abs() < 0.01);
    }

    #[test]
    fn it_fits_exactly_at_the_boundary() {
        assert!(!markdown(MARKDOWN_NEED).folds());
    }

    #[test]
    fn it_folds_one_pixel_short() {
        assert!(markdown(MARKDOWN_NEED - 1.0).folds());
    }

    #[test]
    fn a_tab_without_a_toggle_counts_neither_it_nor_its_gap() {
        let plain = ViewerHeaderFit {
            toggle: 0.0,
            ..markdown(0.0)
        };
        let need = MARKDOWN_NEED - 130.0 - GAP;
        assert!((plain.inline_width() - need).abs() < 0.01);
        assert!(
            !ViewerHeaderFit {
                width: need,
                ..plain.clone()
            }
            .folds()
        );
        assert!(
            ViewerHeaderFit {
                width: need - 1.0,
                ..plain
            }
            .folds()
        );
    }

    #[test]
    fn no_actions_count_no_action_width_or_gap() {
        let bare = ViewerHeaderFit {
            actions: Vec::new(),
            ..markdown(0.0)
        };
        let need = MARKDOWN_NEED - 330.0 - 4.0 * GAP;
        assert!((bare.inline_width() - need).abs() < 0.01);
        assert!(
            !ViewerHeaderFit {
                width: need,
                ..bare
            }
            .folds()
        );
    }

    #[test]
    fn a_very_long_name_folds_a_wide_header() {
        let long = ViewerHeaderFit {
            name: 2000.0,
            ..markdown(1920.0)
        };
        assert!(!markdown(1920.0).folds());
        assert!(long.folds());
    }

    #[test]
    fn the_folder_minimum_grows_with_the_text() {
        let big = ViewerHeaderFit {
            text: 16.0,
            ..markdown(MARKDOWN_NEED)
        };
        assert!(big.folds(), "2.5 ems of 16 px text need 10 px more");
    }
}
