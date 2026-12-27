//! Focus follows the pointer: whether a pointer move onto a pane focuses it,
//! and where the pointer last was in each window, so a pane that slides under
//! a still pointer takes no focus.

use std::collections::HashMap;

use gpui::{Pixels, Point, WindowId};

/// What decides whether a pointer move over a pane focuses it.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of one moment, each of which alone keeps focus where it is"
)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct MoveFacts {
    /// The General setting is on.
    pub(crate) enabled: bool,
    /// The pointer is not where it last was in the window.
    pub(crate) moved: bool,
    pub(crate) window_active: bool,
    /// A mouse button is down: a drag or a selection is under way.
    pub(crate) button_held: bool,
    /// The pane is its tab's focused one already, and has the keyboard.
    pub(crate) pane_focused: bool,
    /// A menu, a dialog or another overlay is open over the window's panes.
    pub(crate) covered: bool,
    /// Nothing outside the panes holds the window's keyboard.
    pub(crate) keyboard_in_panes: bool,
}

/// Whether the move focuses the pane it is over.
pub(crate) fn focuses(facts: MoveFacts) -> bool {
    facts.enabled
        && facts.moved
        && facts.window_active
        && !facts.button_held
        && !facts.pane_focused
        && !facts.covered
        && facts.keyboard_in_panes
}

/// Where each window's pointer last was.
#[derive(Debug, Default)]
pub(crate) struct LastPointer(HashMap<WindowId, Point<Pixels>>);

impl LastPointer {
    /// The pointer is at `position` of `window`; returns whether that is a
    /// move, not a repeat of where it last was there.
    pub(crate) fn note(&mut self, window: WindowId, position: Point<Pixels>) -> bool {
        self.0.insert(window, position) != Some(position)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{WindowId, point, px};

    use super::{LastPointer, MoveFacts, focuses};

    /// A move that focuses its pane.
    const FOCUSES: MoveFacts = MoveFacts {
        enabled: true,
        moved: true,
        window_active: true,
        button_held: false,
        pane_focused: false,
        covered: false,
        keyboard_in_panes: true,
    };

    #[test]
    fn a_move_with_every_fact_right_focuses() {
        assert!(focuses(FOCUSES));
    }

    #[test]
    fn the_setting_off_keeps_focus() {
        assert!(!focuses(MoveFacts {
            enabled: false,
            ..FOCUSES
        }));
    }

    #[test]
    fn a_pointer_that_did_not_move_keeps_focus() {
        assert!(!focuses(MoveFacts {
            moved: false,
            ..FOCUSES
        }));
    }

    #[test]
    fn an_inactive_window_keeps_focus() {
        assert!(!focuses(MoveFacts {
            window_active: false,
            ..FOCUSES
        }));
    }

    #[test]
    fn a_held_button_keeps_focus() {
        assert!(!focuses(MoveFacts {
            button_held: true,
            ..FOCUSES
        }));
    }

    #[test]
    fn a_pane_focused_already_is_left_alone() {
        assert!(!focuses(MoveFacts {
            pane_focused: true,
            ..FOCUSES
        }));
    }

    #[test]
    fn something_open_over_the_panes_keeps_focus() {
        assert!(!focuses(MoveFacts {
            covered: true,
            ..FOCUSES
        }));
    }

    #[test]
    fn a_keyboard_outside_the_panes_keeps_focus() {
        assert!(!focuses(MoveFacts {
            keyboard_in_panes: false,
            ..FOCUSES
        }));
    }

    #[test]
    fn only_a_new_position_in_its_window_is_a_move() {
        let (main, popout) = (WindowId::from(1), WindowId::from(2));
        let at = point(px(10.0), px(20.0));
        let mut last = LastPointer::default();
        assert!(last.note(main, at), "the first position seen");
        assert!(!last.note(main, at));
        assert!(last.note(popout, at), "another window's own position");
        assert!(!last.note(main, at), "which the first window keeps");
        assert!(last.note(main, point(px(11.0), px(20.0))));
    }
}
